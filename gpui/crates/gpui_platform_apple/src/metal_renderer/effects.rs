//! Draws scenes that hold groups: rounded clips in place, and opacity, transforms, fades
//! and blurs through textures of their own.

use super::*;
use gpui::{Corners, PaintGroup, ScaledPixels, TransformationMatrix, point};
use objc2_metal::{MTLBlitCommandEncoder, MTLOrigin, MTLSize};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hasher},
};

/// The buffer slot every vertex and fragment shader reads [`FrameState`] from.
const FRAME_BUFFER_INDEX: usize = 9;
const MAX_CLIPS: usize = 4;
/// Textures are sized in steps of this, so that small changes reuse them.
const TEXTURE_STEP: u32 = 64;
const MAX_TEXTURE_SIDE: u32 = 16384;
/// Frames an unused texture is kept for.
const TEXTURE_LIFETIME: u64 = 120;

type Texture = Retained<ProtocolObject<dyn MTLTexture>>;
type Encoder = Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>;
type Commands = ProtocolObject<dyn MTLCommandBuffer>;
type Pipeline = Retained<ProtocolObject<dyn MTLRenderPipelineState>>;

#[derive(Clone, Copy)]
#[repr(C)]
struct FrameState {
    origin: [f32; 2],
    clip_count: u32,
    blend_opaque: u32,
    rects: [[f32; 4]; MAX_CLIPS],
    radii: [[f32; 4]; MAX_CLIPS],
}

/// The size of the target and the scene coordinates of its first pixel.
#[derive(Clone, Copy)]
#[repr(C)]
struct ViewportState {
    width: i32,
    height: i32,
    x: i32,
    y: i32,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct CompositeState {
    quad: [f32; 4],
    inverse: [f32; 6],
    box_bounds: [f32; 4],
    radii: [f32; 4],
    fade: [f32; 4],
    texture_origin: [f32; 2],
    texels_per_pixel: [f32; 2],
    used: [f32; 2],
    opacity: f32,
    clip: u32,
    backdrop: u32,
    saturate_by: f32,
    hold_edges: u32,
    pad: u32,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct BlurState {
    used: [f32; 2],
    scale: f32,
    sigma: f32,
    step: [f32; 2],
    radius: i32,
    mirror: u32,
}

/// Instance data for a scene and for every group inside it.
pub(super) struct SceneBindings {
    own: InstanceBindings,
    gradients: InstanceBinding,
    groups: Vec<SceneBindings>,
}

pub(super) fn write_scene(
    scene: &Scene,
    writer: &mut InstanceBufferWriter,
) -> Result<SceneBindings> {
    Ok(SceneBindings {
        own: write_instances(scene, writer)?,
        gradients: writer.write(&scene.gradients)?,
        groups: scene
            .groups
            .iter()
            .map(|group| write_scene(&group.content, writer))
            .collect::<Result<_>>()?,
    })
}

/// A rendered picture and how its texels map to device pixels.
#[derive(Clone)]
struct Picture {
    texture: Texture,
    /// Texels per device pixel.
    scale: f32,
    used: [f32; 2],
}

enum Prepared {
    Inline(Vec<Prepared>),
    Offscreen(Option<Picture>),
}

struct Pooled {
    texture: Texture,
    depth: Option<Texture>,
    frame: u64,
}

pub(super) struct Effects {
    gradients: Pipeline,
    composite: Pipeline,
    blur: Pipeline,
    pool: Vec<Pooled>,
    /// Groups with a cache key, by key and size.
    cached: HashMap<(u64, u32, u32), (Picture, u64)>,
    /// Each backdrop of the last frames, by the order it was drawn in, with a hash of what
    /// was behind it.
    backdrops: Vec<Option<(u64, Picture)>>,
    backdrop_index: usize,
    frame: u64,
}

impl Effects {
    pub(super) fn new(
        device: &ProtocolObject<dyn MTLDevice>,
        library: &ProtocolObject<dyn MTLLibrary>,
    ) -> Result<Self> {
        Ok(Self {
            gradients: build_pipeline_state(
                device,
                library,
                "gradients",
                "gradient_vertex",
                "gradient_fragment",
                MTLPixelFormat::BGRA8Unorm,
                true,
            )?,
            composite: build_composite_pipeline(device, library)?,
            blur: build_blur_pipeline(device, library)?,
            pool: Vec::new(),
            cached: HashMap::new(),
            backdrops: Vec::new(),
            backdrop_index: 0,
            frame: 0,
        })
    }

    fn begin_frame(&mut self) {
        self.frame += 1;
        self.backdrop_index = 0;
        let frame = self.frame;
        self.cached.retain(|_, (_, used)| *used + 2 >= frame);
        self.pool
            .retain(|pooled| pooled.frame + TEXTURE_LIFETIME >= frame);
    }
}

fn build_composite_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
) -> Result<Pipeline> {
    build_effect_pipeline(
        device,
        library,
        "composite_vertex",
        "composite_fragment",
        true,
    )
}

fn build_blur_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
) -> Result<Pipeline> {
    build_effect_pipeline(device, library, "blur_vertex", "blur_fragment", false)
}

/// A pipeline for premultiplied textures: blended over the target inside a frame, or
/// replacing it in a blur pass, which has no depth attachment.
fn build_effect_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
    vertex: &str,
    fragment: &str,
    in_frame: bool,
) -> Result<Pipeline> {
    let function = |name: &str| {
        library
            .newFunctionWithName(&NSString::from_str(name))
            .with_context(|| format!("loading shader function {name}"))
    };
    let descriptor = MTLRenderPipelineDescriptor::new();
    let vertex_function = function(vertex)?;
    let fragment_function = function(fragment)?;
    descriptor.setVertexFunction(Some(&vertex_function));
    descriptor.setFragmentFunction(Some(&fragment_function));
    // SAFETY: Index zero is within the pipeline's color attachment array.
    let color = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
    color.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
    if in_frame {
        color.setBlendingEnabled(true);
        color.setRgbBlendOperation(MTLBlendOperation::Add);
        color.setAlphaBlendOperation(MTLBlendOperation::Add);
        color.setSourceRGBBlendFactor(MTLBlendFactor::One);
        color.setSourceAlphaBlendFactor(MTLBlendFactor::One);
        color.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        color.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        descriptor.setDepthAttachmentPixelFormat(MTLPixelFormat::Depth32Float);
    }
    device
        .newRenderPipelineStateWithDescriptor_error(&descriptor)
        .with_context(|| format!("creating the {fragment} pipeline"))
}

/// One render target being encoded into. The encoder can be ended to read the target
/// back and begun again over what is there.
struct Pass<'a> {
    commands: &'a Commands,
    target: Texture,
    depth: Texture,
    viewport: ViewportState,
    frame: FrameState,
    depth_scale: f32,
    /// The scene behind a backdrop, when this pass draws the frame itself.
    cacheable: Option<&'a Scene>,
    encoder: Option<Encoder>,
}

impl Pass<'_> {
    fn begin(&mut self, clear: Option<f64>) -> Result<()> {
        let descriptor = MTLRenderPassDescriptor::new();
        // SAFETY: Index zero is within the render pass's color attachment array.
        let color = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
        color.setTexture(Some(&self.target));
        color.setStoreAction(MTLStoreAction::Store);
        match clear {
            Some(alpha) => {
                color.setLoadAction(MTLLoadAction::Clear);
                color.setClearColor(MTLClearColor {
                    red: 0.,
                    green: 0.,
                    blue: 0.,
                    alpha,
                });
            }
            None => color.setLoadAction(MTLLoadAction::Load),
        }
        let depth = descriptor.depthAttachment();
        depth.setTexture(Some(&self.depth));
        depth.setLoadAction(MTLLoadAction::Clear);
        depth.setClearDepth(0.0);
        // The depth buffer is only needed within this pass.
        depth.setStoreAction(MTLStoreAction::DontCare);
        let encoder = self
            .commands
            .renderCommandEncoderWithDescriptor(&descriptor)
            .context("creating render command encoder")?;
        self.encoder = Some(encoder);
        self.bind();
        Ok(())
    }

    fn end(&mut self) {
        if let Some(encoder) = self.encoder.take() {
            encoder.endEncoding();
        }
    }

    fn encoder(&self) -> Result<Encoder> {
        self.encoder.clone().context("the render pass has ended")
    }

    /// Sets what every pipeline reads, after a new encoder or a change of state.
    fn bind(&self) {
        let Some(encoder) = &self.encoder else {
            return;
        };
        // SAFETY: Metal copies each value, and they match the shader arguments at these slots.
        unsafe {
            encoder.setVertexBytes_length_atIndex(
                ptr::NonNull::from(&self.viewport).cast(),
                mem::size_of_val(&self.viewport),
                GlobalInputIndex::ViewportSize as usize,
            );
            encoder.setVertexBytes_length_atIndex(
                ptr::NonNull::from(&self.depth_scale).cast(),
                mem::size_of_val(&self.depth_scale),
                GlobalInputIndex::DepthScale as usize,
            );
            encoder.setVertexBytes_length_atIndex(
                ptr::NonNull::from(&self.frame).cast(),
                mem::size_of_val(&self.frame),
                FRAME_BUFFER_INDEX,
            );
            encoder.setFragmentBytes_length_atIndex(
                ptr::NonNull::from(&self.frame).cast(),
                mem::size_of_val(&self.frame),
                FRAME_BUFFER_INDEX,
            );
        }
    }

    fn set_depth(&self, near: f64, far: f64) -> Result<()> {
        self.encoder()?.setViewport(MTLViewport {
            originX: 0.0,
            originY: 0.0,
            width: self.viewport.width as f64,
            height: self.viewport.height as f64,
            znear: near,
            zfar: far,
        });
        Ok(())
    }
}

fn frame_state(origin: [f32; 2], blend_opaque: bool) -> FrameState {
    FrameState {
        origin,
        clip_count: 0,
        blend_opaque: blend_opaque as u32,
        rects: [[0.; 4]; MAX_CLIPS],
        radii: [[0.; 4]; MAX_CLIPS],
    }
}

fn rect(bounds: Bounds<ScaledPixels>) -> [f32; 4] {
    [
        bounds.origin.x.0,
        bounds.origin.y.0,
        bounds.size.width.0,
        bounds.size.height.0,
    ]
}

fn corners(radii: Corners<ScaledPixels>) -> [f32; 4] {
    [
        radii.top_left.0,
        radii.top_right.0,
        radii.bottom_right.0,
        radii.bottom_left.0,
    ]
}

/// The whole pixels that cover a rectangle: its origin and size.
fn cover(bounds: Bounds<ScaledPixels>) -> ([i32; 2], [u32; 2]) {
    if bounds.is_empty() {
        return ([0, 0], [0, 0]);
    }
    let left = bounds.origin.x.0.floor();
    let top = bounds.origin.y.0.floor();
    let right = (bounds.origin.x.0 + bounds.size.width.0).ceil();
    let bottom = (bounds.origin.y.0 + bounds.size.height.0).ceil();
    (
        [left as i32, top as i32],
        [
            ((right - left) as u32).min(MAX_TEXTURE_SIDE),
            ((bottom - top) as u32).min(MAX_TEXTURE_SIDE),
        ],
    )
}

fn inverse(matrix: TransformationMatrix) -> [f32; 6] {
    let m = matrix.rotation_scale;
    let t = matrix.translation;
    let determinant = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    if determinant.abs() < 1e-9 {
        return [0., 0., 0., 0., -1e9, -1e9];
    }
    let [a, b, c, d] = [
        m[1][1] / determinant,
        -m[0][1] / determinant,
        -m[1][0] / determinant,
        m[0][0] / determinant,
    ];
    [a, b, c, d, -(a * t[0] + b * t[1]), -(c * t[0] + d * t[1])]
}

/// Whether drawing a group ends the pass around it to read it back.
fn breaks_pass(group: &PaintGroup) -> bool {
    group.params.backdrop_blur > 0.
        || (group.is_inline() && group.content.groups.iter().any(breaks_pass))
}

/// Hashes the bytes that decide what `scene` shows inside `region` up to `order`.
/// Returns false when something there can change without its instance data changing.
fn hash_beneath(
    scene: &Scene,
    order: u32,
    region: Bounds<ScaledPixels>,
    hasher: &mut DefaultHasher,
) -> bool {
    fn bytes<T>(value: &T, hasher: &mut DefaultHasher) {
        // SAFETY: Scene primitives are `repr(C)` without padding, as the GPU requires.
        hasher.write(unsafe {
            slice::from_raw_parts((value as *const T).cast::<u8>(), mem::size_of::<T>())
        });
    }
    macro_rules! hash {
        ($list:ident) => {
            for item in scene.$list.iter().filter(|item| item.order <= order) {
                if item.bounds.intersects(&region) {
                    let mut item = *item;
                    item.order = 0;
                    bytes(&item, hasher);
                }
            }
        };
    }
    hash!(quads);
    hash!(gradients);
    hash!(shadows);
    hash!(underlines);
    hash!(monochrome_sprites);
    hash!(subpixel_sprites);
    hash!(polychrome_sprites);
    let surface_beneath = scene
        .surfaces
        .iter()
        .any(|s| s.order <= order && s.bounds.intersects(&region));
    // A path's instance data is not all reachable from here.
    if surface_beneath || !scene.paths.is_empty() {
        return false;
    }
    for group in scene.groups.iter().filter(|group| group.order < order) {
        if !group.screen_bounds().intersects(&region) {
            continue;
        }
        let params = &group.params;
        let matrix = group.matrix();
        bytes(&matrix, hasher);
        bytes(&rect(params.bounds), hasher);
        bytes(&rect(params.content_mask.bounds), hasher);
        bytes(&corners(params.corner_radii), hasher);
        hasher.write_u32(group.opacity().to_bits());
        hasher.write_u32(params.blur.to_bits());
        hasher.write_u32(params.backdrop_blur.to_bits());
        hasher.write_u8(params.clip as u8);
        match params.cache_key {
            Some(key) => hasher.write_u64(key),
            None => {
                let everywhere = group.extent;
                if !hash_beneath(&group.content, u32::MAX, everywhere, hasher) {
                    return false;
                }
            }
        }
    }
    true
}

impl MetalRenderer {
    pub(super) fn draw_scene_to_texture(
        &mut self,
        scene: &Scene,
        bindings: &SceneBindings,
        texture: &ProtocolObject<dyn MTLTexture>,
        viewport_size: Size<DevicePixels>,
        surface_textures: &mut Vec<CFRetained<CVMetalTexture>>,
    ) -> Result<Retained<Commands>> {
        let command_buffer = self
            .command_queue
            .commandBuffer()
            .context("creating command buffer")?;
        self.effects.begin_frame();
        let prepared = self.prepare(&command_buffer, scene, bindings, surface_textures)?;

        let mut pass = Pass {
            commands: &command_buffer,
            target: texture.retain(),
            depth: self.depth_texture_matching(texture)?,
            viewport: ViewportState {
                width: viewport_size.width.0,
                height: viewport_size.height.0,
                x: 0,
                y: 0,
            },
            frame: frame_state([0., 0.], false),
            depth_scale: quad_depth_scale(scene.quads.len()),
            cacheable: Some(scene),
            encoder: None,
        };
        pass.begin(Some(if self.opaque { 1. } else { 0. }))?;
        let result = self.draw_scene(
            &mut pass,
            scene,
            bindings,
            &prepared,
            None,
            surface_textures,
        );
        pass.end();
        result?;
        Ok(command_buffer)
    }

    /// Renders the textures of every group that needs one, innermost first.
    fn prepare(
        &mut self,
        commands: &Commands,
        scene: &Scene,
        bindings: &SceneBindings,
        surface_textures: &mut Vec<CFRetained<CVMetalTexture>>,
    ) -> Result<Vec<Prepared>> {
        let mut prepared = Vec::with_capacity(scene.groups.len());
        for (group, bindings) in scene.groups.iter().zip(&bindings.groups) {
            if group.is_inline() {
                let children =
                    self.prepare(commands, &group.content, bindings, surface_textures)?;
                prepared.push(Prepared::Inline(children));
                continue;
            }
            let (origin, size) = cover(self.rendered_bounds(group));
            if size[0] == 0 || size[1] == 0 {
                prepared.push(Prepared::Offscreen(None));
                continue;
            }
            let key = group.params.cache_key.map(|key| (key, size[0], size[1]));
            if let Some(key) = key
                && let Some((picture, used)) = self.effects.cached.get_mut(&key)
            {
                *used = self.effects.frame;
                prepared.push(Prepared::Offscreen(Some(picture.clone())));
                continue;
            }
            let children = self.prepare(commands, &group.content, bindings, surface_textures)?;
            let (target, depth) = self.pooled_target(size, true)?;
            let allocated = [target.width() as i32, target.height() as i32];
            let mut pass = Pass {
                commands,
                target: target.clone(),
                depth: depth.context("a group pass needs a depth texture")?,
                viewport: ViewportState {
                    width: allocated[0],
                    height: allocated[1],
                    x: origin[0],
                    y: origin[1],
                },
                frame: frame_state([origin[0] as f32, origin[1] as f32], true),
                depth_scale: quad_depth_scale(group.content.quads.len()),
                cacheable: None,
                encoder: None,
            };
            pass.begin(Some(0.))?;
            let result = self.draw_scene(
                &mut pass,
                &group.content,
                bindings,
                &children,
                Some(1.0),
                surface_textures,
            );
            pass.end();
            result?;
            let mut picture = Picture {
                texture: target,
                scale: 1.,
                used: [size[0] as f32, size[1] as f32],
            };
            if group.params.blur > 0. {
                picture = self.blur(commands, picture, group.params.blur, false)?;
            } else if group.params.smooth {
                for _ in 0..2 {
                    picture = self.halve(commands, picture, true)?;
                }
            }
            if let Some(key) = key {
                self.keep(&picture);
                self.effects
                    .cached
                    .insert(key, (picture.clone(), self.effects.frame));
            }
            prepared.push(Prepared::Offscreen(Some(picture)));
        }
        Ok(prepared)
    }

    /// The part of a group's content that has to be in its texture.
    fn rendered_bounds(&self, group: &PaintGroup) -> Bounds<ScaledPixels> {
        let bounds = group.content_bounds();
        let still = group.params.animation.is_none()
            && group.params.cache_key.is_none()
            && group.matrix() == TransformationMatrix::unit();
        if still {
            let reach = ScaledPixels((group.params.blur * 3.).ceil());
            bounds.intersect(&group.params.content_mask.bounds.dilate(reach))
        } else {
            bounds
        }
    }

    /// A cleared-on-use texture at least this large, not yet used this frame.
    fn pooled_target(
        &mut self,
        size: [u32; 2],
        with_depth: bool,
    ) -> Result<(Texture, Option<Texture>)> {
        let step = |side: u32| side.div_ceil(TEXTURE_STEP) * TEXTURE_STEP;
        let (width, height) = (step(size[0]) as usize, step(size[1]) as usize);
        let frame = self.effects.frame;
        let found = self.effects.pool.iter().position(|pooled| {
            pooled.frame != frame
                && pooled.texture.width() == width
                && pooled.texture.height() == height
        });
        let index = match found {
            Some(index) => index,
            None => {
                let texture = self.new_texture(
                    width,
                    height,
                    MTLPixelFormat::BGRA8Unorm,
                    MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
                    MTLStorageMode::Private,
                )?;
                self.effects.pool.push(Pooled {
                    texture,
                    depth: None,
                    frame,
                });
                self.effects.pool.len() - 1
            }
        };
        if with_depth && self.effects.pool[index].depth.is_none() {
            let storage = if self.is_apple_gpu {
                MTLStorageMode::Memoryless
            } else {
                MTLStorageMode::Private
            };
            let depth = self.new_texture(
                width,
                height,
                MTLPixelFormat::Depth32Float,
                MTLTextureUsage::RenderTarget,
                storage,
            )?;
            self.effects.pool[index].depth = Some(depth);
        }
        let pooled = &mut self.effects.pool[index];
        pooled.frame = frame;
        Ok((pooled.texture.clone(), pooled.depth.clone()))
    }

    /// Takes a picture out of the pool, so that it lasts beyond the frame.
    fn keep(&mut self, picture: &Picture) {
        self.effects.pool.retain(|pooled| {
            !ptr::eq(
                Retained::as_ptr(&pooled.texture),
                Retained::as_ptr(&picture.texture),
            )
        });
    }

    fn new_texture(
        &self,
        width: usize,
        height: usize,
        format: MTLPixelFormat,
        usage: MTLTextureUsage,
        storage: MTLStorageMode,
    ) -> Result<Texture> {
        let descriptor = MTLTextureDescriptor::new();
        // SAFETY: The sides are positive and at most the device's limit.
        unsafe {
            descriptor.setWidth(width);
            descriptor.setHeight(height);
        }
        descriptor.setPixelFormat(format);
        descriptor.setUsage(usage);
        descriptor.setStorageMode(storage);
        self.device
            .newTextureWithDescriptor(&descriptor)
            .context("allocating a group texture")
    }

    /// Blurs a picture with a Gaussian of `sigma` device pixels, at a resolution low
    /// enough that the kernel stays short.
    fn blur(
        &mut self,
        commands: &Commands,
        source: Picture,
        sigma: f32,
        mirror: bool,
    ) -> Result<Picture> {
        let mut factor = 1u32;
        let mut current = source;
        while sigma / factor as f32 > 4. && current.used[0].min(current.used[1]) > 16. {
            current = self.halve(commands, current, mirror)?;
            factor *= 2;
        }
        // Halving averages boxes, which is already part of the blur asked for.
        let box_variance = (factor * factor - 1) as f32 / 12.;
        let sigma = (sigma * sigma - box_variance).max(0.01).sqrt() / factor as f32;
        for step in [[1., 0.], [0., 1.]] {
            let state = BlurState {
                used: current.used,
                scale: 1.,
                sigma,
                step,
                radius: (sigma * 3.).ceil() as i32,
                mirror: mirror as u32,
            };
            current = self.blur_pass(commands, &current, state, current.used)?;
        }
        current.scale = 1. / factor as f32;
        Ok(current)
    }

    fn halve(&mut self, commands: &Commands, source: Picture, mirror: bool) -> Result<Picture> {
        let used = [source.used[0] / 2., source.used[1] / 2.];
        let state = BlurState {
            used: source.used,
            scale: 2.,
            sigma: 1.,
            step: [0., 0.],
            radius: 0,
            mirror: mirror as u32,
        };
        let mut halved = self.blur_pass(commands, &source, state, used)?;
        halved.scale = source.scale / 2.;
        Ok(halved)
    }

    fn blur_pass(
        &mut self,
        commands: &Commands,
        source: &Picture,
        state: BlurState,
        used: [f32; 2],
    ) -> Result<Picture> {
        let size = [used[0].ceil() as u32, used[1].ceil() as u32];
        let (target, _) = self.pooled_target(size, false)?;
        let descriptor = MTLRenderPassDescriptor::new();
        // SAFETY: Index zero is within the render pass's color attachment array.
        let color = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
        color.setTexture(Some(&target));
        color.setLoadAction(MTLLoadAction::Clear);
        color.setClearColor(MTLClearColor {
            red: 0.,
            green: 0.,
            blue: 0.,
            alpha: 0.,
        });
        color.setStoreAction(MTLStoreAction::Store);
        let encoder = commands
            .renderCommandEncoderWithDescriptor(&descriptor)
            .context("creating blur command encoder")?;
        encoder.setViewport(MTLViewport {
            originX: 0.0,
            originY: 0.0,
            width: size[0] as f64,
            height: size[1] as f64,
            znear: 0.0,
            zfar: 1.0,
        });
        encoder.setRenderPipelineState(&self.effects.blur);
        // SAFETY: Metal copies the state, and the texture matches the shader's slot.
        unsafe {
            encoder.setFragmentBytes_length_atIndex(
                ptr::NonNull::from(&state).cast(),
                mem::size_of_val(&state),
                0,
            );
            encoder.setFragmentTexture_atIndex(Some(&source.texture), 0);
            encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
        }
        encoder.endEncoding();
        Ok(Picture {
            texture: target,
            scale: source.scale,
            used,
        })
    }

    /// Draws a scene into a pass. `flat` puts everything at one depth, for content drawn
    /// inside a group; otherwise opaque quads get a pass of their own first.
    fn draw_scene(
        &mut self,
        pass: &mut Pass,
        scene: &Scene,
        bindings: &SceneBindings,
        prepared: &[Prepared],
        flat: Option<f64>,
        surface_textures: &mut Vec<CFRetained<CVMetalTexture>>,
    ) -> Result<()> {
        // Where the opaque pass has to stop, because a later group reads the target.
        let mut splits = Vec::new();
        if flat.is_none() {
            for group in scene.groups.iter().filter(|group| breaks_pass(group)) {
                splits.push(
                    scene
                        .quads
                        .partition_point(|quad| quad.order <= group.order),
                );
            }
        }
        splits.push(scene.quads.len());
        let mut splits = splits.into_iter();
        let mut opaque_start = 0;
        let mut draw_opaque = |renderer: &Self, pass: &Pass| -> Result<()> {
            let Some(end) = splits.next() else {
                return Ok(());
            };
            if flat.is_none() && end > opaque_start {
                let encoder = pass.encoder()?;
                pass.set_depth(0.0, 1.0)?;
                renderer.draw_opaque_range(opaque_start..end, &bindings.own, &encoder);
                opaque_start = end;
            }
            Ok(())
        };
        draw_opaque(self, pass)?;

        let mut quad_cursor: u32 = 0;
        let mut path_tile_cursor = 0;
        for batch in scene.batches() {
            let cursor_depth =
                flat.unwrap_or_else(|| quad_depth(quad_cursor, pass.depth_scale) as f64);
            if let PrimitiveBatch::Group(index) = batch {
                let group = &scene.groups[index];
                self.draw_group(
                    pass,
                    group,
                    &bindings.groups[index],
                    &prepared[index],
                    cursor_depth,
                    surface_textures,
                )?;
                if flat.is_none() && breaks_pass(group) {
                    draw_opaque(self, pass)?;
                }
                continue;
            }
            let encoder = pass.encoder()?;
            encoder.setDepthStencilState(Some(&self.depth_test_state));
            // Quad shaders assign each quad its own depth.
            // In every other batch type, the depth is fixed to the position of the quad cursor.
            match flat {
                None if matches!(&batch, PrimitiveBatch::Quads(_)) => pass.set_depth(0.0, 1.0)?,
                _ => pass.set_depth(cursor_depth, cursor_depth)?,
            }
            let own = &bindings.own;
            match batch {
                PrimitiveBatch::Shadows(range) => self.draw_shadows(range, own, &encoder),
                PrimitiveBatch::Quads(range) => {
                    quad_cursor += range.len() as u32;
                    self.draw_quads(range, own, &encoder)
                }
                PrimitiveBatch::Gradients(range) => {
                    self.draw_gradients(range, &bindings.gradients, &encoder)
                }
                PrimitiveBatch::Paths(range) => {
                    let tiles_start = path_tile_cursor;
                    path_tile_cursor += scene.paths[range]
                        .iter()
                        .map(PaintedPath::tile_count)
                        .sum::<usize>();
                    self.draw_path_tiles(tiles_start..path_tile_cursor, own, &encoder)
                }
                PrimitiveBatch::Underlines(range) => self.draw_underlines(range, own, &encoder),
                PrimitiveBatch::MonochromeSprites { texture_id, range } => {
                    self.draw_monochrome_sprites(texture_id, range, own, &encoder)
                }
                PrimitiveBatch::PolychromeSprites { texture_id, range } => {
                    self.draw_polychrome_sprites(texture_id, range, own, &encoder)
                }
                PrimitiveBatch::Surfaces(range) => self.draw_surfaces(
                    &scene.surfaces[range.clone()],
                    range.start,
                    own,
                    &encoder,
                    surface_textures,
                )?,
                PrimitiveBatch::NativeViews(range) => self.draw_native_views(range, own, &encoder),
                PrimitiveBatch::SubpixelSprites { .. } | PrimitiveBatch::Group(_) => {
                    unreachable!()
                }
            }
        }
        Ok(())
    }

    fn draw_opaque_range(
        &self,
        quads: Range<usize>,
        instance_bindings: &InstanceBindings,
        encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>,
    ) {
        // The vertex shader counts down from this, front to back.
        let end = quads.end as u32;
        encoder.setRenderPipelineState(&self.opaque_quads_pipeline_state);
        encoder.setDepthStencilState(Some(&self.depth_write_state));
        // SAFETY: The range lies in the scene's quads, which match the shader layout.
        unsafe {
            encoder.setVertexBuffer_offset_atIndex(
                Some(&instance_bindings.quads.buffer),
                instance_bindings.quads.offset,
                QuadInputIndex::Quads as usize,
            );
            encoder.setVertexBytes_length_atIndex(
                ptr::NonNull::from(&end).cast(),
                mem::size_of_val(&end),
                QuadInputIndex::QuadCount as usize,
            );
            encoder.drawPrimitives_vertexStart_vertexCount_instanceCount_baseInstance(
                MTLPrimitiveType::TriangleStrip,
                0,
                4,
                quads.len(),
                0,
            );
        }
    }

    fn draw_gradients(
        &self,
        gradients: Range<usize>,
        binding: &InstanceBinding,
        encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>,
    ) {
        encoder.setRenderPipelineState(&self.effects.gradients);
        // SAFETY: The range lies in the uploaded gradients, which match the shader layout.
        unsafe {
            encoder.setVertexBuffer_offset_atIndex(Some(&binding.buffer), binding.offset, 2);
            encoder.setFragmentBuffer_offset_atIndex(Some(&binding.buffer), binding.offset, 2);
            encoder.drawPrimitives_vertexStart_vertexCount_instanceCount_baseInstance(
                MTLPrimitiveType::TriangleStrip,
                0,
                4,
                gradients.len(),
                gradients.start,
            );
        }
    }

    fn draw_group(
        &mut self,
        pass: &mut Pass,
        group: &PaintGroup,
        bindings: &SceneBindings,
        prepared: &Prepared,
        depth: f64,
        surface_textures: &mut Vec<CFRetained<CVMetalTexture>>,
    ) -> Result<()> {
        if group.params.backdrop_blur > 0. {
            self.draw_backdrop(pass, group, depth)?;
        }
        match prepared {
            Prepared::Inline(children) => {
                let saved = pass.frame;
                let clips = pass.frame.clip_count as usize;
                if group.params.clip && clips < MAX_CLIPS {
                    pass.frame.rects[clips] = rect(group.params.bounds);
                    pass.frame.radii[clips] = corners(group.params.corner_radii);
                    pass.frame.clip_count += 1;
                }
                pass.frame.blend_opaque = 1;
                pass.bind();
                let result = self.draw_scene(
                    pass,
                    &group.content,
                    bindings,
                    children,
                    Some(depth),
                    surface_textures,
                );
                pass.frame = saved;
                pass.bind();
                result
            }
            Prepared::Offscreen(None) => Ok(()),
            Prepared::Offscreen(Some(picture)) => {
                let params = &group.params;
                let matrix = group.matrix();
                let shown = gpui::transformed(&matrix, group.content_bounds())
                    .intersect(&params.content_mask.bounds);
                let (origin, _) = cover(self.rendered_bounds(group));
                let state = CompositeState {
                    quad: rect(shown),
                    inverse: inverse(matrix),
                    box_bounds: rect(params.bounds),
                    radii: corners(params.corner_radii),
                    fade: [
                        params.fade.top.0,
                        params.fade.right.0,
                        params.fade.bottom.0,
                        params.fade.left.0,
                    ],
                    texture_origin: [origin[0] as f32, origin[1] as f32],
                    texels_per_pixel: [picture.scale, picture.scale],
                    used: picture.used,
                    opacity: group.opacity(),
                    clip: params.clip as u32,
                    backdrop: 0,
                    saturate_by: 1.,
                    hold_edges: (params.smooth && params.blur == 0.) as u32,
                    pad: 0,
                };
                self.composite(pass, &state, &picture.texture, depth)
            }
        }
    }

    fn composite(
        &self,
        pass: &Pass,
        state: &CompositeState,
        texture: &ProtocolObject<dyn MTLTexture>,
        depth: f64,
    ) -> Result<()> {
        if state.quad[2] <= 0. || state.quad[3] <= 0. {
            return Ok(());
        }
        let encoder = pass.encoder()?;
        pass.set_depth(depth, depth)?;
        encoder.setDepthStencilState(Some(&self.depth_test_state));
        encoder.setRenderPipelineState(&self.effects.composite);
        // SAFETY: Metal copies the state, and it and the texture match the shader's slots.
        unsafe {
            encoder.setVertexBytes_length_atIndex(
                ptr::NonNull::from(state).cast(),
                mem::size_of_val(state),
                2,
            );
            encoder.setFragmentBytes_length_atIndex(
                ptr::NonNull::from(state).cast(),
                mem::size_of_val(state),
                2,
            );
            encoder.setFragmentTexture_atIndex(Some(texture), 0);
            encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::TriangleStrip, 0, 4);
        }
        Ok(())
    }

    /// Blurs what the pass holds behind a group and draws it back there.
    fn draw_backdrop(&mut self, pass: &mut Pass, group: &PaintGroup, depth: f64) -> Result<()> {
        let params = &group.params;
        let matrix = group.matrix();
        let target = Bounds {
            origin: point(
                ScaledPixels(pass.viewport.x as f32),
                ScaledPixels(pass.viewport.y as f32),
            ),
            size: size(
                ScaledPixels(pass.viewport.width as f32),
                ScaledPixels(pass.viewport.height as f32),
            ),
        };
        let region = gpui::transformed(&matrix, params.bounds).intersect(&target);
        let (origin, extent) = cover(region);
        let shown = region.intersect(&params.content_mask.bounds);
        if extent[0] == 0 || extent[1] == 0 || shown.is_empty() {
            return Ok(());
        }

        let slot = self.effects.backdrop_index;
        self.effects.backdrop_index += 1;
        // A group inside another is ordered against its siblings, not the whole frame.
        let hash = pass
            .cacheable
            .filter(|scene| scene.groups.iter().any(|other| ptr::eq(other, group)))
            .and_then(|scene| {
                let mut hasher = DefaultHasher::new();
                hasher.write_u32(params.backdrop_blur.to_bits());
                for value in [origin[0] as u32, origin[1] as u32, extent[0], extent[1]] {
                    hasher.write_u32(value);
                }
                hash_beneath(scene, group.order, region, &mut hasher).then(|| hasher.finish())
            });
        let cached = self.effects.backdrops.get(slot).and_then(|entry| {
            let (cached_hash, picture) = entry.as_ref()?;
            (Some(*cached_hash) == hash).then(|| picture.clone())
        });
        let picture = match cached {
            Some(picture) => picture,
            None => {
                pass.end();
                let (copy, _) = self.pooled_target(extent, false)?;
                let blit = pass
                    .commands
                    .blitCommandEncoder()
                    .context("creating blit command encoder")?;
                // SAFETY: The region lies inside both textures, which share a pixel format.
                unsafe {
                    blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                        &pass.target,
                        0,
                        0,
                        MTLOrigin {
                            x: (origin[0] - pass.viewport.x) as usize,
                            y: (origin[1] - pass.viewport.y) as usize,
                            z: 0,
                        },
                        MTLSize {
                            width: extent[0].min((pass.viewport.x + pass.viewport.width - origin[0]) as u32) as usize,
                            height: extent[1].min((pass.viewport.y + pass.viewport.height - origin[1]) as u32) as usize,
                            depth: 1,
                        },
                        &copy,
                        0,
                        0,
                        MTLOrigin { x: 0, y: 0, z: 0 },
                    );
                }
                blit.endEncoding();
                let copy = Picture {
                    texture: copy,
                    scale: 1.,
                    used: [extent[0] as f32, extent[1] as f32],
                };
                let picture = self.blur(pass.commands, copy, params.backdrop_blur, true)?;
                pass.begin(None)?;
                if self.effects.backdrops.len() <= slot {
                    self.effects.backdrops.resize_with(slot + 1, || None);
                }
                self.effects.backdrops[slot] = hash.map(|hash| {
                    self.keep(&picture);
                    (hash, picture.clone())
                });
                picture
            }
        };

        let state = CompositeState {
            quad: rect(shown),
            inverse: inverse(matrix),
            box_bounds: rect(params.bounds),
            radii: corners(params.backdrop_radii),
            fade: [0.; 4],
            texture_origin: [origin[0] as f32, origin[1] as f32],
            texels_per_pixel: [picture.scale, picture.scale],
            used: picture.used,
            opacity: group.opacity(),
            clip: 1,
            backdrop: 1,
            saturate_by: params.saturate,
            hold_edges: 0,
            pad: 0,
        };
        self.composite(pass, &state, &picture.texture, depth)
    }
}
