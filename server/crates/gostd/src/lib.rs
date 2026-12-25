//! What the saved files and messages take from Go's standard library: JSON
//! read with Go's rules, times, path functions, quoting and ids.

pub mod decode;
pub mod fs;
pub mod path;
pub mod process;
pub mod text;
pub mod time;

pub mod syntax;
pub use decode::{Field, Raw, from_slice, from_str, lossy};
pub use fs::{errno, op_error};
pub use text::{fields, float_g, quote, trim, trim_bytes};
pub use time::Time;

#[doc(hidden)]
pub use serde as __serde;

/// Random bytes from the operating system.
pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    for chunk in out.chunks_mut(256) {
        // SAFETY: the pointer and length describe one live, writable slice.
        let ok = unsafe { libc::getentropy(chunk.as_mut_ptr().cast(), chunk.len()) };
        assert_eq!(ok, 0, "the system gave no random bytes");
    }
    out
}

/// The first `len` characters of random bytes in lower-case base32.
pub fn base32_id<const N: usize>(len: usize) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let (mut acc, mut bits) = (0u32, 0);
    let mut out = String::new();
    for b in random::<N>() {
        acc = acc << 8 | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ALPHABET[(acc >> bits & 31) as usize]));
        }
        acc &= (1 << bits) - 1;
    }
    out.truncate(len);
    out
}

/// Whether text is a prefix followed by 16 base32 characters, the shape of the
/// ids that name files.
pub fn is_id(prefix: &str, text: &str) -> bool {
    text.strip_prefix(prefix).is_some_and(|rest| {
        rest.len() == 16 && rest.bytes().all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7'))
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids_have_their_shape() {
        let id = super::base32_id::<10>(16);
        assert!(super::is_id("", &id), "{id}");
        assert!(!super::is_id("sess_", "sess_aaaaaaaaaaaaaaa1"));
        assert!(!super::is_id("sess_", "sess_aaaaaaaaaaaaaaaa\n"));
        assert_ne!(id, super::base32_id::<10>(16));
    }
}
