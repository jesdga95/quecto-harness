import { mount } from "svelte";
import "../app.css";
import "./gallery.css";
import Gallery from "./Gallery.svelte";

// The palette follows the system.
const dark = matchMedia("(prefers-color-scheme: dark)");
const paint = () => (document.documentElement.dataset.scheme = dark.matches ? "dark" : "light");
dark.addEventListener("change", paint);
paint();

export default mount(Gallery, { target: document.getElementById("gallery")! });
