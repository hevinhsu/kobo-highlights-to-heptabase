// Executed against the library DOM. No app state, cookies, tokens or download
// configurations are inspected. Only book metadata is returned to Rust.
export function extractCatalog(document) {
  const widget = document.querySelector('.LibraryWidget');
  if (!widget) throw new Error('LIBRARY_SCHEMA');
  const rows = [...widget.querySelectorAll('.item-wrapper')];
  const books = rows.map(row => {
    const title = row.querySelector('.title')?.textContent.trim();
    if (!title) throw new Error('LIBRARY_SCHEMA');
    const readLink = [...row.querySelectorAll('a[href]')].find(a => {
      try { return new URL(a.href).hostname === 'readnow.kobo.com'; } catch { return false; }
    });
    const metadata = JSON.parse(row.getAttribute('data-track-info') || '{}');
    const id = readLink ? new URL(readLink.href).pathname.slice(1) : metadata.productId;
    if (!/^[a-zA-Z0-9_-]{1,128}$/.test(id || '')) throw new Error('LIBRARY_SCHEMA');
    return { id, title, author: [...row.querySelectorAll('a[href*="/author/"]')].map(a => a.textContent.trim()).join('、'), readable: !!readLink };
  });
  const totalMatch = widget.textContent.match(/(?:所有項目|All items)\s*\(([\d,]+)\)/i);
  if (!totalMatch) throw new Error('LIBRARY_TOTAL_UNKNOWN');
  return { books, total: Number(totalMatch[1].replaceAll(',', '')) };
}

export function mergePage(accumulated, page, expectedTotal) {
  if (!Array.isArray(page.books) || page.total !== expectedTotal) throw new Error('LIBRARY_CHANGED');
  const seen = new Set(accumulated.map(b => b.id));
  const fresh = [];
  for (const book of page.books) {
    if (!seen.has(book.id)) { fresh.push(book); seen.add(book.id); }
  }
  if (page.books.length && !fresh.length) throw new Error('PAGINATION_LOOP');
  const merged = [...accumulated, ...fresh];
  if (merged.length > expectedTotal) throw new Error('LIBRARY_CHANGED');
  return merged;
}
