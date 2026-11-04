import { mkdir, readFile, writeFile, rename, chmod, access, open, unlink } from 'node:fs/promises';
import path from 'node:path';
import { extractCatalog, mergePage } from './catalog.mjs';
import { parseHTML } from 'linkedom';

const [action, stateDir, bookId] = process.argv.slice(2);
const errors = {
  AUTH_REQUIRED: 'Kobo 尚未登入或登入已過期，請按 L 重新登入。',
  LIBRARY_SCHEMA: 'Kobo 書庫格式已變更，無法可靠解析書目。',
  LIBRARY_TOTAL_UNKNOWN: '無法確認 Kobo 書庫總數，拒絕將部分書目當成完整清單。',
  LIBRARY_CHANGED: 'Kobo 書庫在讀取期間改變，請重新整理。',
  PAGINATION_LOOP: 'Kobo 分頁沒有前進，已停止以避免回傳不完整書目。',
  PAGINATION_UNSUPPORTED: '書庫尚有其他頁，但未找到可用的下一頁控制項。',
  PARTIAL_ANNOTATIONS: 'annotations 尚有分頁；目前不會將部分資料匯出。',
  EMPTY_ANNOTATIONS: '此書沒有可匯出的劃線或筆記。',
  INVALID_RESPONSE: 'Kobo 沒有回傳預期的 annotations JSON。',
  BRIDGE_BUSY: '另一個 Kobo 工作正在執行；請完成或結束該工作後再試。',
};
let browser, api, lock;
let authPath;

function fail(code) { throw new Error(code); }
async function saveState(context) {
  const tmp = `${authPath}.tmp`;
  await writeFile(tmp, JSON.stringify(await context.storageState()), { mode: 0o600 });
  await chmod(tmp, 0o600);
  await rename(tmp, authPath);
}

async function loadCatalog(client) {
  let url = 'https://www.kobo.com/tw/zh/library/books';
  let accumulated = [], expectedTotal;
  const visited = new Set();
  while (url) {
    if (visited.has(url)) fail('PAGINATION_LOOP');
    visited.add(url);
    const response = await client.get(url, { maxRedirects: 0, timeout: 30000 });
    if ([301,302,303,307,308,401,403].includes(response.status())) fail('AUTH_REQUIRED');
    if (response.status() !== 200) fail('INVALID_RESPONSE');
    const html = await response.text();
    if (Buffer.byteLength(html) > 16 * 1024 * 1024) fail('INVALID_RESPONSE');
    const { document } = parseHTML(html);
    const result = extractCatalog(document);
    expectedTotal ??= result.total;
    accumulated = mergePage(accumulated, result, expectedTotal);
    if (accumulated.length === expectedTotal) break;
    const next = [...document.querySelectorAll('.LibraryWidget a[href]')].find(a => a.rel === 'next' || /^(下一頁|下一個|Next|Next page)$/i.test((a.getAttribute('aria-label') || a.textContent).trim()));
    if (!next || next.getAttribute('aria-disabled') === 'true') fail('PAGINATION_UNSUPPORTED');
    const nextUrl = new URL(next.getAttribute('href'), url);
    if (nextUrl.origin !== 'https://www.kobo.com' || nextUrl.pathname !== '/tw/zh/library/books') fail('PAGINATION_UNSUPPORTED');
    url = nextUrl.href;
  }
  return { books: accumulated, complete: true, fetched_at: new Date().toISOString() };
}

async function main() {
  if (!['login', 'books', 'annotations'].includes(action) || !stateDir) fail('INVALID_RESPONSE');
  if (action === 'annotations' && !/^[a-zA-Z0-9_-]{1,128}$/.test(bookId || '')) fail('INVALID_RESPONSE');
  await mkdir(stateDir, { recursive: true, mode: 0o700 });
  const lockPath = path.join(stateDir, 'bridge.lock');
  try { lock = await open(lockPath, 'wx', 0o600); }
  catch {
    let stale = false;
    try { const pid = Number(await readFile(lockPath, 'utf8')); if (Number.isSafeInteger(pid) && pid > 0) { try { process.kill(pid, 0); } catch (e) { stale = e.code === 'ESRCH'; } } } catch {}
    if (!stale) fail('BRIDGE_BUSY');
    await unlink(lockPath);
    try { lock = await open(lockPath, 'wx', 0o600); } catch { fail('BRIDGE_BUSY'); }
  }
  await lock.writeFile(String(process.pid));
  authPath = path.join(stateDir, 'kobo-session.json');
  const { chromium, request } = await import('playwright');
  let storageState;
  try { await access(authPath); storageState = authPath; }
  catch { if (action !== 'login') fail('AUTH_REQUIRED'); }
  if (action === 'login') {
    browser = await chromium.launch({ channel: 'chrome', headless: false });
    const context = await browser.newContext({ storageState, locale: 'zh-TW' });
    const page = await context.newPage();
    page.setDefaultTimeout(20000);
    await page.goto('https://www.kobo.com/tw/zh/library/books', { waitUntil: 'domcontentloaded' });
    await page.waitForURL(url => url.hostname === 'www.kobo.com' && url.pathname === '/tw/zh/library/books', { timeout: 300000 });
    await page.locator('.LibraryWidget').waitFor({ timeout: 300000 });
    const firstReader = page.locator('.LibraryWidget a[href^="https://readnow.kobo.com/"]').first();
    if (await firstReader.count()) {
      const readUrl = new URL(await firstReader.getAttribute('href'));
      const id = readUrl.pathname.slice(1);
      if (!/^[a-zA-Z0-9_-]{1,128}$/.test(id)) fail('LIBRARY_SCHEMA');
      await page.route('https://readingservices.kobo.com/Bookmark/**', route => route.abort());
      await page.route('https://readingservices.kobo.com/AnalyticsTracking', route => route.abort());
      await page.route('**/api/v3/content/**/annotations', route => {
        if (route.request().method() !== 'GET') return route.abort();
        const headers = { ...route.request().headers(), 'cache-control': 'no-cache' };
        delete headers['if-none-match'];
        return route.continue({ headers });
      });
      const observed = page.waitForResponse(r => r.url() === `https://readingservices.kobo.com/api/v3/content/${id}/annotations` && r.status() === 200, { timeout: 60000 });
      observed.catch(() => {});
      await page.goto(readUrl.href, { waitUntil: 'domcontentloaded' });
      try { await observed; } catch { fail('AUTH_REQUIRED'); }
    }
    const clientMetadata = { userAgent: await page.evaluate(() => navigator.userAgent) };
    await writeFile(path.join(stateDir, 'kobo-client.json'), JSON.stringify(clientMetadata), { mode: 0o600 });
    await saveState(context);
    return { logged_in: true };
  }
  let userAgent;
  try { userAgent = JSON.parse(await readFile(path.join(stateDir, 'kobo-client.json'), 'utf8')).userAgent; } catch {}
  api = await request.newContext({ storageState, userAgent });
  if (action === 'books') {
    const catalog = await loadCatalog(api);
    await saveState(api);
    return catalog;
  }
  // Only direct HTTPS GETs after login; never open a reader or update bookmarks.
  const endpoint = `https://readingservices.kobo.com/api/v3/content/${bookId}/annotations`;
  const response = await api.get(endpoint, { headers: { 'Accept': 'application/json', 'Cache-Control': 'no-cache', 'Origin': 'https://readnow.kobo.com', 'Referer': 'https://readnow.kobo.com/' }, maxRedirects: 0, timeout: 30000 });
  if ([301,302,303,307,308,401,403].includes(response.status())) fail('AUTH_REQUIRED');
  if (response.status() !== 200) fail('INVALID_RESPONSE');
  const raw = await response.text();
  if (Buffer.byteLength(raw) > 8 * 1024 * 1024) fail('INVALID_RESPONSE');
  let payload;
  try { payload = JSON.parse(raw); } catch { fail('INVALID_RESPONSE'); }
  if (!Array.isArray(payload.annotations)) fail('INVALID_RESPONSE');
  if (payload.nextPageOffsetToken !== null) fail('PARTIAL_ANNOTATIONS');
  await saveState(api);
  return { payload, fetched_at: new Date().toISOString() };
}

try {
  const result = await main();
  process.stdout.write(JSON.stringify({ ok: true, ...result }));
} catch (error) {
  const code = Object.keys(errors).find(code => String(error.message).includes(code)) || (error.code === 'ERR_MODULE_NOT_FOUND' ? 'BRIDGE_DEPENDENCY' : 'BRIDGE_FAILED');
  const message = errors[code] || (code === 'BRIDGE_DEPENDENCY' ? '請先在專案目錄執行 npm ci，安裝 Kobo browser bridge。' : 'Kobo browser bridge 執行失敗；請確認 Chrome 已安裝、網路與登入狀態。');
  // Playwright exceptions can contain URLs or response data: never forward them.
  process.stdout.write(JSON.stringify({ ok: false, code, message }));
  process.exitCode = 1;
} finally {
  await browser?.close().catch(() => {});
  await api?.dispose().catch(() => {});
  if (lock) { await lock.close(); await unlink(path.join(stateDir, 'bridge.lock')).catch(() => {}); }
}
