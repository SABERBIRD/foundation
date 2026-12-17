// Pictures made larger stay sharp (docs/decisions.md, «Pictures on the screen: small ones stay sharp»).
//
// Whenever a picture is drawn larger than it is, it is first enlarged by a whole number of times with no smoothing
// (each pixel becomes an n×n square, n the smallest whole number at or above the scale needed), then smoothed down
// to the exact size. This is the libretro «sharp-bilinear» way: pixel art keeps hard, even pixels at any scale,
// a photo looks as before. Making a picture smaller stays the browser's ordinary smoothed drawing. The same holds
// for every picture: nothing looks at what is in it, and no label decides it.
//
// Two places use it: the viewer draws the part of the picture on screen into a canvas (drawSharp, from app.js),
// and every other <img> (the grid, lists, the strip, cards) gets, once loaded, an n× copy made with no smoothing
// that the browser then smooths down to the tile (below).

// «Розтягувати малі картинки на весь екран» in «Параметри»: off by default (a small picture opens at its own size)
const FILL_KEY = "ql-fill";
let fillSmall = false;
try { fillSmall = localStorage.getItem(FILL_KEY) === "on"; } catch (e) { /* off */ }
function setFillSmall(on) {
  fillSmall = !!on;
  try { localStorage.setItem(FILL_KEY, fillSmall ? "on" : "off"); } catch (e) { /* this run only */ }
  document.dispatchEvent(new Event("fill-small"));
}

// The scale a picture opens at in the viewer: one larger than the stage shrinks to fit it; a smaller one stays at
// its own size, or fills the stage when «Розтягувати малі картинки на весь екран» is on.
function fitScale(w, h, sw, sh) {
  if (!w || !h || !sw || !sh) return 1;
  const fit = Math.min(sw / w, sh / h);
  return fillSmall ? fit : Math.min(1, fit);
}

// the whole number a picture is first enlarged by when each of its pixels is to be `d` device pixels wide
function wholeStep(d) {
  return Math.max(1, Math.ceil(d - 1e-6));
}

// Draws `img` on `ctx` with its pixel (0, 0) at (ox, oy) and each pixel `d` device pixels wide (d > 1), only the
// part that falls on the canvas: enlarged by a whole number with no smoothing, then smoothed down to `d`.
const sharpTmp = document.createElement("canvas");
const SHARP_MAX_SIDE = 16384, SHARP_MAX_AREA = 48e6;
function drawSharp(ctx, img, ox, oy, d, tmp = sharpTmp) {
  const cw = ctx.canvas.width, ch = ctx.canvas.height;
  const nw = img.naturalWidth || img.width, nh = img.naturalHeight || img.height; // a picture or a canvas
  const x0 = Math.max(0, Math.floor(-ox / d)), y0 = Math.max(0, Math.floor(-oy / d));
  const x1 = Math.min(nw, Math.ceil((cw - ox) / d)), y1 = Math.min(nh, Math.ceil((ch - oy) / d));
  if (x1 <= x0 || y1 <= y0) return 0;
  const sw = x1 - x0, sh = y1 - y0;
  let n = wholeStep(d);
  // the in-between picture is never larger than a canvas may be (it holds only what is on the screen, so this
  // only bites on a huge screen); a step smaller then is smoothed up the last bit
  while (n > 1 && (sw * n > SHARP_MAX_SIDE || sh * n > SHARP_MAX_SIDE || sw * n * sh * n > SHARP_MAX_AREA)) n--;
  tmp.width = sw * n;
  tmp.height = sh * n;
  const t = tmp.getContext("2d");
  t.imageSmoothingEnabled = false;
  t.drawImage(img, x0, y0, sw, sh, 0, 0, sw * n, sh * n);
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = "high";
  ctx.drawImage(tmp, 0, 0, sw * n, sh * n, ox + x0 * d, oy + y0 * d, sw * d, sh * d);
  return n;
}

// ---- every other picture: an n× copy with no smoothing, which the browser smooths down to the tile ----------
// The copy is made once per picture and size step and kept for the run (pictures that need it are small).
const sharpCopies = new Map(); // "src|n" -> Promise<blob url | null>
const sharpMade = new Set(); // the blob urls made here
const SHARP_COPY_SIDE = 4096;

function sharpCopy(src, n) {
  const key = `${src}|${n}`;
  let p = sharpCopies.get(key);
  if (p) return p;
  p = new Promise((done) => {
    // read again with CORS, so the canvas may be turned into a file (the archive's files are served to the window
    // with Access-Control-Allow-Origin); a picture that cannot be read so stays as it is
    const im = new Image();
    im.crossOrigin = "anonymous";
    im.decoding = "async";
    im.onload = () => {
      try {
        const c = document.createElement("canvas");
        c.width = im.naturalWidth * n;
        c.height = im.naturalHeight * n;
        const x = c.getContext("2d");
        x.imageSmoothingEnabled = false;
        x.drawImage(im, 0, 0, c.width, c.height);
        c.toBlob((b) => {
          if (!b) return done(null);
          const u = URL.createObjectURL(b);
          sharpMade.add(u);
          done(u);
        }, "image/png");
      } catch (e) {
        done(null);
      }
    };
    im.onerror = () => done(null);
    im.src = src;
  });
  sharpCopies.set(key, p);
  return p;
}

// a picture not laid out yet (a lazy tile, a page not shown) is looked at again once it has a size
const sharpWait = new ResizeObserver((items) => {
  for (const it of items) {
    if (!it.contentRect.width) continue;
    sharpWait.unobserve(it.target);
    sharpen(it.target);
  }
});

function sharpen(img) {
  const src = img.currentSrc || img.src;
  if (!src || sharpMade.has(src) || src.startsWith("data:") || /\.svg($|\?)/i.test(src)) return;
  const nw = img.naturalWidth, nh = img.naturalHeight;
  if (!nw || !nh) return;
  const w = img.offsetWidth, h = img.offsetHeight;
  if (!w || !h) return sharpWait.observe(img);
  // the largest scale the tile may draw it at (cover fills the tile, contain fits in it)
  let n = wholeStep(Math.max(w / nw, h / nh) * (window.devicePixelRatio || 1));
  while (n > 1 && (nw * n > SHARP_COPY_SIDE || nh * n > SHARP_COPY_SIDE)) n--;
  if (n < 2) return;
  // hidden the moment it loads and shown once sharp, so it is drawn once
  img.classList.add("sharpening");
  sharpCopy(src, n).then((u) => {
    if (u && (img.currentSrc || img.src) === src) img.src = u;
    img.classList.remove("sharpening");
  });
}

// every <img> in the window, whoever made it; the viewer's own picture is drawn by the viewer, and the small preview
// standing in there for a moment stays as it is
document.addEventListener("load", (e) => {
  const img = e.target;
  if (!(img instanceof HTMLImageElement) || img.classList.contains("ql-img") || img.classList.contains("ql-standin")) return;
  sharpen(img);
}, true);
