import type { Plugin } from "vite";

export interface GlyphPluginOptions {
  /**
   * The directory holding the `.glyph` sources, relative to Vite's root.
   * Defaults to `glyph.src` in package.json, else `src` when it exists, else
   * the root itself: the rule `glyph build` uses.
   */
  src?: string;
  /** Where `glyph build` writes TypeScript, relative to Vite's root. Defaults to `gen`. */
  out?: string;
}

export default function glyph(options?: GlyphPluginOptions): Plugin;
