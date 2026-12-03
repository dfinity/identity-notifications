// How somebody is drawn: the page's avatars and the service worker's
// notification icons share it, so a sender looks the same in both.

import type { Principal } from "@icp-sdk/core/principal";

/** A principal as it is shown: its first and last groups. */
export const short = (principal: Principal): string => {
  const groups = principal.toText().split("-");
  return groups.length > 1 ? `${groups[0]}…${groups.at(-1)}` : groups[0]!;
};

export const hueOf = (principal: Principal): number => {
  let hash = 2166136261;
  for (const char of principal.toText()) {
    hash = Math.imul(hash ^ char.charCodeAt(0), 16777619);
  }
  return (hash >>> 0) % 360;
};

/** Up to two initials of somebody's name, or the start of their principal. */
export const initialsOf = (
  principal: Principal,
  name: string | undefined,
): string => {
  if (name === undefined) return principal.toText().slice(0, 2).toUpperCase();
  const words = name
    .replace(/_\d+$/, "")
    .split(/\s+/)
    .filter((word) => word !== "");
  const initial = (word: string | undefined): string =>
    word === undefined ? "" : (Array.from(word)[0] ?? "");
  const initials =
    initial(words[0]) + (words.length > 1 ? initial(words.at(-1)) : "");
  return initials === "" ? "?" : initials.toLocaleUpperCase();
};

/** The avatar's colours, as the stylesheet sets them in each scheme. */
export const avatarColours = (
  hue: number,
  dark: boolean,
): { background: string; text: string } =>
  dark
    ? { background: `oklch(0.36 0.06 ${hue})`, text: `oklch(0.92 0.05 ${hue})` }
    : {
        background: `oklch(0.92 0.045 ${hue})`,
        text: `oklch(0.4 0.09 ${hue})`,
      };

/**
 * Where the page records its colour scheme for the service worker, which
 * cannot read it: a cache entry holding "dark" or "light".
 */
export const SCHEME_CACHE = "scheme";
export const SCHEME_KEY = "/__scheme";
