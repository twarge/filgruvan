// Files that a browser can show without running anything in them. The server
// has the last word on that, see `inline_type`.

import { attempt, h } from "./ui.js";

const SHOWN = {
  image: /\.(png|jpe?g|gif|webp|avif)$/i, pdf: /\.pdf$/i, video: /\.(mp4|m4v|mov|webm)$/i, audio: /\.(mp3|m4a|wav)$/i,
  text: /\.(txt|md|log|csv|json|toml|ya?ml|xml|swift|rs|py|c|h|js|css|sh)$/i,
};
export const shownAs = (item) => Object.keys(SHOWN).find((kind) => SHOWN[kind].test(item.name));

/** A file's contents, if a browser can show them. `address` has them for that. */
export const shown = (item, address) => ({
  image: () => h("img", { src: address, alt: item.name }), video: () => h("video", { src: address, controls: true }),
  audio: () => h("audio", { src: address, controls: true }), pdf: () => h("iframe", { src: address, title: item.name }),
  text: () => item.size < 1_000_000 && textOf(address),
})[shownAs(item)]?.();

function textOf(address) {
  const node = h("pre", { tabIndex: 0 });
  attempt(async () => {
    const answer = await fetch(address);
    node.textContent = answer.ok ? await answer.text() : "This file couldn’t be read.";
  });
  return node;
}
