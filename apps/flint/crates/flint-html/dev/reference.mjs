// Reference renders of corpus mail in headless Chromium, to compare Blitz against.
//
//   node crates/flint-html/dev/reference.mjs <ids-file> <out-dir> [width] [jobs]
//
// Needs playwright-core and a Chromium build, outside the repo:
//   npm i --prefix ~/.cache/flint-reference playwright-core
//   npx --prefix ~/.cache/flint-reference playwright-core install chromium-headless-shell
// (or set FLINT_REFERENCE_MODULES to another prefix). Reads mail from $FLINT_CORPUS/html.
//
// Nothing leaves the machine: scripts are off, DNS resolves nowhere, image requests are
// answered with a local gray SVG placeholder sized by the requesting <img>'s width and
// height attributes (else 2x2), exactly as the Blitz harness (examples/corpus.rs) does,
// and every other request except data: URLs is aborted before it is sent. Each message is laid out at
// `width` CSS px on a white page in the light scheme (how its sender saw it), and saved
// as a full-page PNG <out-dir>/<id>.png plus one JSON line per id on stdout.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";

const prefix = process.env.FLINT_REFERENCE_MODULES || path.join(os.homedir(), ".cache/flint-reference");
const { chromium } = createRequire(path.join(prefix, "package.json"))("playwright-core");

const [idsFile, outDir, widthArg, jobsArg] = process.argv.slice(2);
const corpus = process.env.FLINT_CORPUS;
if (!corpus) {
  console.error("FLINT_CORPUS not set; nothing to do");
  process.exit(0);
}
if (!idsFile || !outDir) {
  console.error("usage: reference.mjs <ids-file> <out-dir> [width] [jobs]");
  process.exit(2);
}
const width = Number(widthArg || 700);
const jobs = Number(jobsArg || 6);
const MAX_HEIGHT = 20000;
// Initial viewport height: scrollHeight never reports less than it
const VH = Number(process.env.FLINT_REFERENCE_VH || 100);
fs.mkdirSync(outDir, { recursive: true });
const ids = fs.readFileSync(idsFile, "utf8").split(/\s+/).filter(Boolean);

function findShell() {
  if (process.env.CHROMIUM) return process.env.CHROMIUM;
  const root = path.join(os.homedir(), ".cache/ms-playwright");
  for (const d of fs.readdirSync(root).sort().reverse()) {
    const p = path.join(root, d, "chrome-headless-shell-linux64/chrome-headless-shell");
    if (d.startsWith("chromium_headless_shell") && fs.existsSync(p)) return p;
  }
  return undefined;
}

const browser = await chromium.launch({
  executablePath: findShell(),
  args: ["--host-resolver-rules=MAP * ~NOTFOUND", "--proxy-server=127.0.0.1:9", "--disable-background-networking"],
});
const context = await browser.newContext({
  viewport: { width, height: VH },
  deviceScaleFactor: 1,
  javaScriptEnabled: false,
  colorScheme: "light",
  offline: true,
});
await context.route("**/*", (route) => {
  if (route.request().url().startsWith("data:")) return route.continue();
  return route.abort();
});

const svg = ([w, h]) =>
  `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><rect width="100%" height="100%" fill="#d0d0d0"/></svg>`;

// The same rule as corpus.rs image_sizes: <img> tags with whole-number width and height
function imageSizes(html) {
  const out = new Map();
  for (const tag of html.match(/<img\b[^>]*>/gi) || []) {
    const attr = (name) => {
      const m = tag.match(new RegExp(`[\\s"']${name}\\s*=\\s*("([^"]*)"|'([^']*)'|([^\\s>]+))`, "i"));
      return m ? (m[2] ?? m[3] ?? m[4]).replace(/&amp;/g, "&") : undefined;
    };
    const num = (v) => {
      const n = v === undefined ? NaN : Math.round(Number(v.trim().replace(/px$/, "")));
      return Number.isInteger(n) && n > 0 && n < 5000 ? n : undefined;
    };
    const src = attr("src"), w = num(attr("width")), h = num(attr("height"));
    if (src && w && h) {
      out.set(src, [w, h]);
      try { out.set(new URL(src).href, [w, h]); } catch {}
    }
  }
  return out;
}

let next = 0;
async function worker() {
  const page = await context.newPage();
  // Per page, so concurrent messages don't share image sizes
  let sizes = new Map();
  await page.route("**/*", (route) => {
    const request = route.request();
    if (request.url().startsWith("data:")) return route.continue();
    if (request.resourceType() === "image") {
      return route.fulfill({ status: 200, contentType: "image/svg+xml", body: svg(sizes.get(request.url()) || [2, 2]) });
    }
    return route.abort();
  });
  while (next < ids.length) {
    const id = ids[next++];
    const out = path.join(outDir, `${id}.png`);
    const t = Date.now();
    try {
      const html = fs.readFileSync(path.join(corpus, "html", `${id}.html`), "utf8");
      sizes = imageSizes(html);
      await page.setContent(html, { waitUntil: "load", timeout: 15000 });
      const size = await page.evaluate(() => {
        const d = document.documentElement;
        return { w: Math.max(d.scrollWidth, document.body?.scrollWidth || 0), h: Math.max(d.scrollHeight, document.body?.scrollHeight || 0) };
      });
      const h = Math.min(Math.max(size.h, 1), MAX_HEIGHT);
      const w = Math.min(Math.max(size.w, width), 4000);
      await page.setViewportSize({ width, height: h });
      await page.screenshot({ path: out, clip: { x: 0, y: 0, width: w, height: h }, timeout: 30000 });
      await page.setViewportSize({ width, height: VH });
      console.log(JSON.stringify({ id, width: size.w, height: size.h, ms: Date.now() - t }));
    } catch (e) {
      console.log(JSON.stringify({ id, error: String(e).slice(0, 200) }));
      await page.close().catch(() => {});
      return worker();
    }
  }
  await page.close();
}
await Promise.all(Array.from({ length: jobs }, worker));
await browser.close();
