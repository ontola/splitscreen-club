// The player's face for the navigation bar, drawn like the character's head:
// a skin circle with the drawn pixels on top. Matches the avatar wire format
// in crates/gamenight-protocol/src/avatar.rs and the head layout in studio.js.
const SIZE = 48, HEAD = { x: 24, y: 28, r: 12 };
const LEGACY_TRANSPARENT = '#0f172a';
// The visible crop: the head plus room above it for hats and hair.
const CROP = { x: 7, y: 6, side: 34 };
type Profile = { skin_color?: string, avatar?: string };

function pixels(text: string | undefined): { w: number, h: number, px: (string | null)[] } | null {
  try {
    const o = JSON.parse(text || 'null');
    if (Array.isArray(o)) { const w = Math.sqrt(o.length); return Number.isInteger(w) ? { w, h: w, px: o.map(c => c === LEGACY_TRANSPARENT ? null : c) } : null; }
    if (o?.v === 1 && Array.isArray(o.px) && o.w * o.h === o.px.length && o.w <= SIZE && o.h <= SIZE) return { w: o.w, h: o.h, px: o.px };
  } catch {}
  return null;
}

/** A data URL of the face, or null when there is nothing to draw. */
export function faceImage(profile: Profile | null): string | null {
  if (!profile) return null;
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = CROP.side;
  const ctx = canvas.getContext('2d');
  if (!ctx) return null;
  ctx.translate(-CROP.x, -CROP.y);
  ctx.fillStyle = /^#[0-9a-f]{6}$/i.test(profile.skin_color || '') ? profile.skin_color! : '#f5e9be';
  ctx.beginPath(); ctx.arc(HEAD.x, HEAD.y, HEAD.r, 0, Math.PI * 2); ctx.fill();
  const face = pixels(profile.avatar);
  if (face) {
    // Older 32 and 16 pixel drawings keep their place on the head.
    const ox = face.w === 32 ? 14 : face.w === 16 ? 22 : Math.floor((SIZE - face.w) / 2);
    const oy = face.h === 32 ? 15 : face.h === 16 ? 23 : Math.floor((SIZE - face.h) / 2);
    face.px.forEach((color, i) => {
      if (typeof color !== 'string' || !/^#[0-9a-f]{6}([0-9a-f]{2})?$/i.test(color)) return;
      ctx.fillStyle = color;
      ctx.fillRect(ox + i % face.w, oy + Math.floor(i / face.w), 1, 1);
    });
  }
  return canvas.toDataURL();
}

function savedProfile(): Profile | null {
  try { return JSON.parse(localStorage.getItem('gamenight_saved_profile') || 'null'); } catch { return null; }
}

/** Who is looking: `signedIn` is null when the server did not say. */
export type Visitor = { face: string | null, signedIn: boolean | null };

/** The signed-in account's face on the website, else the one saved on this device. */
export async function loadVisitor(local: boolean): Promise<Visitor> {
  let signedIn: boolean | null = null;
  if (!local) {
    try {
      const response = await fetch('/v1/me', { cache: 'no-store', signal: AbortSignal.timeout(10000) });
      if (response.ok) return { face: faceImage((await response.json()).profile), signedIn: true };
      if (response.status === 401) signedIn = false;
    } catch {}
  }
  return { face: faceImage(savedProfile()), signedIn };
}
