// Renders card.html to web/og-image.jpg (1200x630), the link preview image
// for splitscreen.club. Needs Playwright with Chromium and Python Pillow.
const { chromium } = require('playwright');
const path = require('path');
const { execFileSync } = require('child_process');
(async () => {
  const png = path.join(require('os').tmpdir(), 'og-image.png');
  const out = path.join(__dirname, '../../web/og-image.jpg');
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1200, height: 630 }, deviceScaleFactor: 1 });
  await page.goto('file://' + path.join(__dirname, 'card.html'));
  await page.evaluate(() => document.fonts.ready);
  await page.screenshot({ path: png });
  await browser.close();
  // JPEG keeps it far under WhatsApp's ~300 KB preview limit.
  execFileSync('python3', ['-c', `from PIL import Image;Image.open(${JSON.stringify(png)}).convert('RGB').save(${JSON.stringify(out)},quality=86,optimize=True,progressive=True)`]);
  console.log('wrote', out);
})();
