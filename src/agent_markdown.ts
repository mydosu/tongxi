import { renderMath, withMath } from './math';
import { isRemote } from './transport';
const LOCAL_LINK = /(!?)\[([^\]\n]*)\]\(<?((?:[A-Za-z]:[\\/]|\\\\|file:\/\/\/)[^<>()\n]+?)>?\)/g;
/** Small, escaped text renderer. Native output cannot insert HTML or scripts. */
export function agentMarkdown(text: string, escape: (value: string | number) => string): string {
  const inline = (line: string) => line.split(/(`[^`]*`)/g).map(piece => piece.startsWith('`') && piece.endsWith('`')
    // 代码里的星号转义掉，最后统一找 **…**，这样粗体里可以夹代码。
    ? `<code>${escape(piece.slice(1, -1)).replace(/\*/g, '&#42;')}</code>`
    : withMath(piece, localFiles)).join('').replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>');
  // 成员发图发文件：`![说明](本机绝对路径)` 显示图片，`[文件名](本机绝对路径)` 显示成可定位的文件。
  function localFiles(plain: string) {
    let html = '', last = 0;
    for (const match of plain.matchAll(LOCAL_LINK)) {
      let path = match[3].trim();
      if (path.startsWith('file:///')) try { path = decodeURIComponent(path.slice(8)); } catch { path = path.slice(8); }
      const label = match[2].trim() || path.split(/[\\/]/).pop() || path;
      html += escape(plain.slice(last, match.index)) + (match[1]
        ? `<img class="md-image" data-local-image="${escape(path)}" alt="${escape(label)}" title="${escape(path)}">`
        // 手机上没有资源管理器：文件只显示名字，不给「在本机定位」的按钮（网关也不放开 reveal_file）。
        : isRemote
          ? `<span class="md-file" title="${escape(path)}"><span aria-hidden="true">▤</span>${escape(label)}</span>`
          : `<button type="button" class="md-file" data-local-file="${escape(path)}" title="${escape(path)}"><span aria-hidden="true">▤</span>${escape(label)}</button>`);
      last = match.index! + match[0].length;
    }
    return html + escape(plain.slice(last));
  }
  const output: string[] = [];
  let paragraph: string[] = [];
  let list: 'ul' | 'ol' | null = null;
  let fence: string | null = null;
  let code: string[] = [];
  const flush = () => { if (paragraph.length) output.push(`<p>${paragraph.map(inline).join('<br>')}</p>`); paragraph = []; };
  const closeList = () => { if (list) output.push(`</${list}>`); list = null; };
  // 连续几行 `| … |`：第二行是 `|---|` 分隔行才排成表格，否则照普通段落显示（流式中分隔行还没到也一样）。
  let table: string[] = [];
  const cells = (row: string) => row.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map(cell => cell.trim());
  const flushTable = () => {
    if (!table.length) return;
    const rows = table; table = [];
    if (rows.length < 2 || !/^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/.test(rows[1])) { paragraph.push(...rows); return; }
    const align = cells(rows[1]).map(cell => cell.endsWith(':') ? (cell.startsWith(':') ? 'center' : 'right') : '');
    const row = (line: string, tag: 'th' | 'td') => `<tr>${cells(line).map((cell, i) => `<${tag}${align[i] ? ` style="text-align:${align[i]}"` : ''}>${inline(cell)}</${tag}>`).join('')}</tr>`;
    output.push(`<div class="md-table"><table><thead>${row(rows[0], 'th')}</thead><tbody>${rows.slice(2).map(line => row(line, 'td')).join('')}</tbody></table></div>`);
  };
  // 跨行的公式块（`$$` 或 `\[` 独占一行开头、后面几行才闭合）整体交给 KaTeX。
  let math: { close: string; lines: string[] } | null = null;
  for (const line of text.split('\n')) {
    if (!fence && !math && /^\s*\|.*\|\s*$/.test(line)) { if (!table.length) { flush(); closeList(); } table.push(line); continue; }
    flushTable();
    if (math) {
      const end = line.indexOf(math.close);
      if (end < 0) { math.lines.push(line); continue; }
      math.lines.push(line.slice(0, end));
      output.push(renderMath(math.lines.join('\n'), true) || `<pre><code>${escape(math.lines.join('\n'))}</code></pre>`);
      math = null;
      continue;
    }
    const open = !fence && line.trim().match(/^(\$\$|\\\[)(.*)$/);
    if (open && !open[2].includes(open[1] === '$$' ? '$$' : '\\]')) { flush(); closeList(); math = { close: open[1] === '$$' ? '$$' : '\\]', lines: [open[2]] }; continue; }
    const marker = line.match(/^\s*(`{3,}|~{3,})/);
    if (fence) {
      if (marker && marker[1][0] === fence[0] && marker[1].length >= fence.length) {
        output.push(`<pre><code>${escape(code.join('\n'))}</code></pre>`); fence = null; code = [];
      } else code.push(line);
      continue;
    }
    if (marker) { flush(); closeList(); fence = marker[1]; continue; }
    const item = line.match(/^\s*(?:([-*+])|\d+[.)])\s+(.+)$/);
    if (item) {
      flush(); const kind = item[1] ? 'ul' : 'ol';
      if (list !== kind) { closeList(); list = kind; output.push(`<${kind}>`); }
      output.push(`<li>${inline(item[2])}</li>`); continue;
    }
    closeList();
    if (!line.trim()) { flush(); continue; }
    const heading = line.match(/^#{1,6}\s+(.+)$/);
    if (heading) { flush(); output.push(`<h3>${inline(heading[1])}</h3>`); continue; }
    if (/^>\s?/.test(line)) { flush(); output.push(`<blockquote>${inline(line.replace(/^>\s?/, ''))}</blockquote>`); continue; }
    paragraph.push(line);
  }
  flushTable(); flush(); closeList();
  if (fence) output.push(`<pre><code>${escape(code.join('\n'))}</code></pre>`);
  // 流式中还没闭合的公式块先按原文显示，闭合后再渲染。
  if (math) output.push(`<p>${escape(math.close === '$$' ? '$$' : '\\[')}${math.lines.map(line => escape(line)).join('<br>')}</p>`);
  return output.join('');
}
