// The editor of the composer body and of the reply box. The app injects
// this file as a user script. The page has no script of its own: its
// Content-Security-Policy blocks all page script, also script in a
// signature or in pasted content.
//
// Messages to the app go through `window.ipc.postMessage` as JSON. See
// `Message` in `editor.rs`. The app calls the functions on `window.fax`.
(() => {
  'use strict';
  const post = (message) => window.ipc.postMessage(JSON.stringify(message));
  let doc = null;
  // The range of the selection when the user pressed cmd-k.
  let saved = null;
  // The HTML of the signature as the app gave it, after the clean step.
  // When the signature has this HTML at send, the app sends its own copy.
  let original = null;
  // The document got a signature, or the user removed it. A signature
  // that arrives after that does not go in.
  let settled = false;
  // The user removed the signature. A change of the From address does not
  // bring one back.
  let removed = false;
  // The user chose the signature in the menu. A change of the From address
  // keeps it.
  let chosen = false;
  // The signature goes below the quote.
  let below = false;
  // The state before the last change of the signature by the app, for undo.
  // An edit of the user clears it.
  let sigUndo = null;
  // The key of the signature that the app knows, or null without one.
  let lastSig;
  // The document got a quote, or the user removed it. As `settled`.
  let quoteSettled = false;
  let lastEmpty = null;
  let lastHeight = 0;

  const signature = () => doc.querySelector('[data-fax-signature]');
  const quote = () => doc.querySelector('[data-fax-quote]');
  const bodyNodes = () => [...doc.childNodes].filter((n) => n !== signature() && n !== quote());
  const esc = (s) =>
    s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

  // ---- clean ----

  // Elements that go away with their content.
  const DROP = new Set(['SCRIPT', 'STYLE', 'IFRAME', 'FRAME', 'FRAMESET', 'OBJECT', 'EMBED',
    'APPLET', 'FORM', 'INPUT', 'BUTTON', 'TEXTAREA', 'SELECT', 'LINK', 'META', 'BASE', 'TITLE',
    'HEAD', 'TEMPLATE', 'NOSCRIPT', 'SVG', 'MATH', 'AUDIO', 'VIDEO', 'SOURCE', 'TRACK', 'PORTAL',
    'DIALOG']);
  const SAFE_HREF = /^(https?:|mailto:|tel:|#)/i;
  const SAFE_SRC = /^(https:|data:image\/)/i;

  // Remove script, event attributes and unsafe URLs. Keep `style`, because
  // a signature needs it. The CSP blocks script also if this step fails.
  function clean(root) {
    for (const el of [...root.querySelectorAll('*')]) {
      if (DROP.has(el.tagName.toUpperCase())) {
        el.remove();
        continue;
      }
      for (const attr of [...el.attributes]) {
        const name = attr.name.toLowerCase();
        const value = attr.value.trim();
        const bad =
          name.startsWith('on') ||
          ['srcdoc', 'formaction', 'contenteditable', 'id', 'class', 'srcset', 'ping',
            'data-fax-signature', 'http-equiv'].includes(name) || name.startsWith('data-fax-') ||
          ((name === 'href' || name === 'xlink:href') && !SAFE_HREF.test(value)) ||
          (name === 'src' && !SAFE_SRC.test(value)) ||
          (name === 'background' && !SAFE_SRC.test(value)) ||
          (name === 'style' && /url\s*\(|expression\s*\(/i.test(value));
        if (bad) el.removeAttribute(attr.name);
      }
    }
    return root;
  }

  // A parsed document runs no script and loads nothing.
  const parse = (html) => new DOMParser().parseFromString(html, 'text/html').body;

  // ---- serializer ----
  // Two forms of HTML: `mail` gives the HTML part with the inline styles of
  // `markdown.rs`. The other form gives plain tags for the editor.

  const BLOCK = new Set(['P', 'DIV', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'UL', 'OL', 'LI',
    'BLOCKQUOTE', 'PRE', 'HR', 'TABLE', 'TBODY', 'THEAD', 'TR', 'TD', 'TH', 'SECTION',
    'ARTICLE', 'HEADER', 'FOOTER', 'ADDRESS', 'CENTER']);
  const CODE_FONT = 'font-family:Menlo,Consolas,monospace;font-size:90%';
  const STYLE = {
    p: 'margin:0 0 12px',
    h1: 'margin:16px 0 8px;font-size:22px',
    h2: 'margin:16px 0 8px;font-size:18px',
    h3: 'margin:16px 0 8px;font-size:16px',
    list: 'margin:0 0 12px;padding-left:24px',
    quote: 'margin:0 0 12px;padding-left:12px;border-left:3px solid #d0d0d0;color:#555555',
    pre: 'margin:0 0 12px;padding:8px 12px;background:#f4f4f5;border-radius:4px;white-space:pre-wrap',
    code: CODE_FONT + ';background:#f4f4f5;padding:1px 4px;border-radius:3px',
  };

  // As `href` in `markdown.rs`.
  function href(url) {
    const scheme = /^[A-Za-z0-9+.-]+:/.test(url);
    if (scheme || !url || url.startsWith('#') || url.startsWith('/')) return url;
    return url.includes('@') ? 'mailto:' + url : 'https://' + url;
  }

  // The zero-width space after a new inline mark, and no-break spaces.
  const text = (s) => s.replace(/\u200b/g, '').replace(/\u00a0/g, ' ');
  const isBlock = (n) => n.nodeType === 1 && BLOCK.has(n.tagName);
  // An image is content: `querySelector` does not find the element itself.
  const blank = (n) => !text(n.textContent).trim() && n.nodeName !== 'IMG' &&
    !(n.querySelector && n.querySelector('img'));

  function inline(nodes, mail) {
    let out = '';
    for (const n of nodes) {
      if (n.nodeType === 3) {
        out += esc(text(n.data));
        continue;
      }
      if (n.nodeType !== 1) continue;
      const inner = () => inline(n.childNodes, mail);
      switch (n.tagName) {
        case 'STRONG': case 'B': out += `<strong>${inner()}</strong>`; break;
        case 'EM': case 'I': out += `<em>${inner()}</em>`; break;
        case 'DEL': case 'S': case 'STRIKE': out += `<del>${inner()}</del>`; break;
        case 'CODE':
          out += mail ? `<code style="${STYLE.code}">${esc(text(n.textContent))}</code>`
            : `<code>${esc(text(n.textContent))}</code>`;
          break;
        case 'A': {
          const url = n.getAttribute('href') || '';
          // The editor form keeps the URL as typed. The text part needs it.
          out += url && SAFE_HREF.test(href(url))
            ? `<a href="${esc(mail ? href(url) : url)}">${inner()}</a>` : inner();
          break;
        }
        case 'BR': out += '<br>'; break;
        case 'IMG': {
          // A remote image of a quote keeps its URL in `data-fax-src`.
          const src = n.getAttribute('src') || n.getAttribute('data-fax-src') || '';
          if (SAFE_SRC.test(src)) {
            out += `<img src="${esc(src)}" alt="${esc(n.getAttribute('alt') || '')}"` +
              (mail ? ' style="max-width:100%">' : '>');
          }
          break;
        }
        // WebKit wraps styled text in spans and fonts. Keep the text.
        default:
          if (isBlock(n)) out += inline(n.childNodes, mail) + ' ';
          else out += inner();
      }
    }
    return out;
  }

  // A trailing `<br>` in a block is a WebKit placeholder.
  const trim = (html) => html.replace(/(<br>)+$/, '');

  function blocks(nodes, mail, tight) {
    let out = '';
    let run = [];
    const flush = () => {
      if (run.length && run.some((n) => !blank(n))) {
        const html = trim(inline(run, mail));
        if (tight) out += html;
        else out += mail ? `<p style="${STYLE.p}">${html}</p>` : `<p>${html}</p>`;
      }
      run = [];
    };
    for (const n of nodes) {
      if (!isBlock(n)) {
        run.push(n);
        continue;
      }
      flush();
      out += block(n, mail, tight);
    }
    flush();
    return out;
  }

  function block(n, mail, tight) {
    const tag = n.tagName;
    switch (tag) {
      case 'H1': case 'H2': case 'H3': case 'H4': case 'H5': case 'H6': {
        if (blank(n)) return '';
        const level = Math.min(3, Number(tag[1]));
        const style = mail ? ` style="${STYLE['h' + level]}"` : '';
        return `<h${level}${style}>${trim(inline(n.childNodes, mail))}</h${level}>`;
      }
      case 'UL': case 'OL': {
        const items = [...n.children].filter((c) => c.tagName === 'LI' && !blank(c));
        if (!items.length) return '';
        const start = tag === 'OL' && n.getAttribute('start') && n.getAttribute('start') !== '1'
          ? ` start="${esc(n.getAttribute('start'))}"` : '';
        const style = mail ? ` style="${STYLE.list}"` : '';
        const lis = items.map((li) => `<li>${blocks(li.childNodes, mail, true)}</li>`).join('');
        return `<${tag.toLowerCase()}${start}${style}>${lis}</${tag.toLowerCase()}>`;
      }
      case 'BLOCKQUOTE': {
        const inner = blocks(n.childNodes, mail, false);
        if (!inner) return '';
        return mail ? `<blockquote style="${STYLE.quote}">${inner}</blockquote>`
          : `<blockquote>${inner}</blockquote>`;
      }
      case 'PRE': {
        const code = esc(text(n.textContent).replace(/\n$/, ''));
        if (!code.trim()) return '';
        return mail ? `<pre style="${STYLE.pre}"><code style="${CODE_FONT}">${code}</code></pre>`
          : `<pre><code>${code}</code></pre>`;
      }
      case 'HR':
        return mail ? '<hr style="border:none;border-top:1px solid #dddddd;margin:16px 0">' : '<hr>';
      default:
        // P, DIV and the other containers. A container with blocks in it
        // gives its blocks.
        if ([...n.childNodes].some(isBlock)) return blocks(n.childNodes, mail, tight);
        if (blank(n)) return '';
        {
          const html = trim(inline(n.childNodes, mail));
          if (tight) return html;
          return mail ? `<p style="${STYLE.p}">${html}</p>` : `<p>${html}</p>`;
        }
    }
  }

  // ---- plain text, as `markdown::to_text` ----

  function inlineText(nodes) {
    let out = '';
    for (const n of nodes) {
      if (n.nodeType === 3) out += text(n.data);
      else if (n.nodeType !== 1) continue;
      else if (n.tagName === 'BR') out += '\n';
      else if (n.tagName === 'IMG') out += n.getAttribute('alt') || '';
      else if (n.tagName === 'A') {
        const label = inlineText(n.childNodes);
        const url = href(n.getAttribute('href') || '');
        const bare = url.replace(/^mailto:/, '');
        out += label === bare || label === n.getAttribute('href') || !url ? label : `${label} (${url})`;
      } else out += inlineText(n.childNodes);
    }
    return out;
  }

  // ---- Markdown, for a template ----

  // Characters that can start a format. A backslash keeps each as text.
  const mdEsc = (s) => s.replace(/[\\`*_[\]<>~#|&]/g, '\\$&');
  // A marker at the start of a line that would make a list or a heading.
  const mdLines = (s) => s.split('\n').map((l) => l.trimStart()
    .replace(/^([-+=])/, '\\$1').replace(/^(\d+)([.)])/, '$1\\$2')).join('\n');
  // A URL in angle brackets, so that spaces and parentheses stay in it.
  const mdUrl = (url) => '<' + url.replace(/[<>\s]/g, encodeURIComponent) + '>';
  const longest = (s) => Math.max(0, ...(s.match(/`+/g) || []).map((t) => t.length));

  // A mark around text. Spaces at the ends stay outside of the mark.
  function mark(m, s) {
    const [, lead, core, trail] = s.match(/^(\s*)([\s\S]*?)(\s*)$/);
    return core ? lead + m + core + m + trail : s;
  }

  // The inline nodes of the editor form as Markdown.
  function mdInline(nodes) {
    let out = '';
    for (const n of nodes) {
      if (n.nodeType === 3) {
        out += mdEsc(text(n.data));
        continue;
      }
      if (n.nodeType !== 1) continue;
      const inner = () => mdInline(n.childNodes);
      switch (n.tagName) {
        case 'STRONG': out += mark('**', inner()); break;
        case 'EM': out += mark('*', inner()); break;
        case 'DEL': out += mark('~~', inner()); break;
        case 'CODE': {
          const code = text(n.textContent);
          const ticks = '`'.repeat(longest(code) + 1);
          const pad = /^`|`$/.test(code) ? ' ' : '';
          out += ticks + pad + code + pad + ticks;
          break;
        }
        case 'A': {
          const url = n.getAttribute('href') || '';
          out += url ? `[${inner()}](${mdUrl(url)})` : inner();
          break;
        }
        case 'BR': out += '\\\n'; break;
        case 'IMG': {
          const src = n.getAttribute('src') || '';
          if (src) out += `![${mdEsc(n.getAttribute('alt') || '')}](${mdUrl(src)})`;
          break;
        }
        default: out += inner();
      }
    }
    return out;
  }

  // The text of the blocks of the editor form. It reads that HTML again,
  // so that the two parts always have the same content. With `md`, it
  // gives Markdown, which `markdown.rs` reads as the same blocks.
  function textBlocks(nodes, md) {
    const para = (n) => (md ? mdLines(mdInline(n)) : inlineText(n));
    const out = [];
    for (const n of nodes) {
      if (n.nodeType !== 1) {
        if (text(n.textContent || '').trim()) out.push(para([n]));
        continue;
      }
      switch (n.tagName) {
        case 'H1': case 'H2': case 'H3':
          out.push((md ? '#'.repeat(Number(n.tagName[1])) + ' ' : '') + para(n.childNodes));
          break;
        case 'BLOCKQUOTE':
          out.push(textBlocks(n.childNodes, md).join('\n\n').split('\n')
            .map((l) => (l ? '> ' + l : '>')).join('\n'));
          break;
        case 'UL': case 'OL': {
          const start = Number(n.getAttribute('start') || 1);
          out.push([...n.children].map((li, i) => {
            const marker = n.tagName === 'OL' ? `${start + i}. ` : '- ';
            const parts = [];
            let run = [];
            for (const c of li.childNodes) {
              if (c.nodeType === 1 && (c.tagName === 'UL' || c.tagName === 'OL' || c.tagName === 'P')) {
                if (run.length) parts.push(para(run));
                run = [];
                parts.push(...textBlocks([c], md));
              } else run.push(c);
            }
            if (run.length) parts.push(para(run));
            const indent = ' '.repeat(marker.length);
            const lines = parts.join('\n').split('\n');
            return marker + lines[0] + lines.slice(1).map((l) => '\n' + (l ? indent + l : '')).join('');
          }).join('\n'));
          break;
        }
        case 'PRE': {
          const code = text(n.textContent);
          const fence = '`'.repeat(Math.max(3, longest(code) + 1));
          out.push(md ? `${fence}\n${code.replace(/\n$/, '')}\n${fence}` : code);
          break;
        }
        case 'HR': out.push('---'); break;
        default: out.push(para(n.childNodes));
      }
    }
    return out;
  }

  // The parts of the message. `signature` is null without a signature,
  // 'original' when it is as the app gave it, or the edited HTML.
  function output() {
    const holder = document.createElement('div');
    bodyNodes().forEach((n) => holder.appendChild(n.cloneNode(true)));
    const html = blocks(holder.childNodes, true, false);
    const parsed = parse(blocks(holder.childNodes, false, false));
    const sig = signature();
    let state = null;
    if (sig && !blank(sig)) {
      state = sig.innerHTML === original ? 'original' : { edited: sig.innerHTML };
    }
    // The content of the quote as the user left it. The app adds the
    // attribution line and the Gmail markup.
    const content = quote() && quote().querySelector('[data-fax-quote-content]');
    let quoted = null;
    if (content && !blank(content)) {
      quoted = {
        html: blocks(content.childNodes, true, false),
        text: textBlocks(parse(blocks(content.childNodes, false, false)).childNodes).join('\n\n'),
        open: quote().hasAttribute('data-open'),
      };
    }
    return {
      t: 'output',
      html,
      text: textBlocks(parsed.childNodes).join('\n\n'),
      empty: !html,
      signature: state,
      quote: quoted,
      markdown: textBlocks(parsed.childNodes, true).join('\n\n'),
    };
  }

  // ---- state ----

  // The height of the content, without the free space below it.
  function height() {
    const range = document.createRange();
    range.selectNodeContents(doc);
    const pad = parseFloat(getComputedStyle(doc).paddingBottom) || 0;
    return Math.ceil(range.getBoundingClientRect().bottom + scrollY + pad);
  }

  // A change of the user. The app saves the draft after a pause.
  function edited() {
    changed();
    post({ t: 'edit' });
  }

  function changed() {
    const sig = signature();
    const key = sig ? sig.getAttribute('data-fax-signature') : null;
    if (key !== lastSig) {
      lastSig = key;
      post({ t: 'signature', key });
    }
    const empty = bodyNodes().every(blank);
    doc.classList.toggle('empty', empty);
    if (empty !== lastEmpty) {
      lastEmpty = empty;
      post({ t: 'changed', empty });
    }
    const h = height();
    if (h !== lastHeight) {
      lastHeight = h;
      post({ t: 'height', px: h });
    }
  }

  // The body starts with a paragraph above the signature, so that the
  // caret has a place for the text.
  function ensureParagraph() {
    const first = doc.firstChild;
    if (!first || first === signature() || first === quote()) {
      const p = document.createElement('p');
      p.appendChild(document.createElement('br'));
      doc.insertBefore(p, first);
    }
  }

  function caretTo(node, offset) {
    const range = document.createRange();
    range.setStart(node, offset);
    range.collapse(true);
    const sel = getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
  }

  // The attribute keeps the key of the signature (`Choice::key` in
  // `signatures.rs`), so that undo also gives back the key.
  function addSignature(html, key) {
    const sig = document.createElement('div');
    sig.setAttribute('data-fax-signature', key || '');
    const parsed = clean(parse(html));
    while (parsed.firstChild) sig.appendChild(parsed.firstChild);
    place(sig);
    original = sig.innerHTML;
  }

  // As in Gmail, the signature is above the quote, or below it when the
  // user wants it there.
  function place(sig) {
    if (below) doc.appendChild(sig);
    else doc.insertBefore(sig, quote());
  }

  // Replace the signature block, or remove it with a null `html`. The text
  // of the user stays. `undo` gives back the old block.
  function replaceSignature(html, key) {
    const old = signature();
    sigUndo = { node: old, removed, chosen };
    if (old) old.remove();
    settled = true;
    removed = html === null;
    if (html !== null) addSignature(html, key);
    ensureParagraph();
    edited();
  }

  // ---- quote ----

  // The original below the text: a bar with the "…" control, the
  // attribution line and the content. Only the content is editable. A
  // reply starts closed, a forward open. The content is hostile mail: it
  // goes through the clean step of a paste, and a remote image keeps its
  // URL in `data-fax-src`, so that the editor does not load it.
  function addQuote(head, html, forward) {
    const make = (tag, attr, textContent) => {
      const el = document.createElement(tag);
      el.setAttribute(attr, '');
      if (textContent !== undefined) {
        el.setAttribute('contenteditable', 'false');
        el.textContent = textContent;
      }
      return el;
    };
    const box = make('div', 'data-fax-quote');
    if (forward) box.setAttribute('data-open', '');
    else box.setAttribute('data-reply', '');
    const bar = make('div', 'data-fax-quote-bar', '');
    const toggle = make('span', 'data-fax-quote-toggle', '\u2022\u2022\u2022');
    toggle.title = 'Show the quoted text (\u2318\u21e7O)';
    bar.append(toggle, make('span', 'data-fax-quote-remove', 'Remove quote'));
    const content = make('div', 'data-fax-quote-content');
    // Parsed documents are inert: nothing in them loads.
    const parsed = parse(blocks(clean(parse(html)).childNodes, false, false));
    for (const img of parsed.querySelectorAll('img[src^="https:" i]')) {
      img.setAttribute('data-fax-src', img.getAttribute('src'));
      img.removeAttribute('src');
    }
    content.append(...parsed.childNodes);
    box.append(bar, make('div', 'data-fax-quote-head', head), content);
    doc.insertBefore(box, below ? signature() : null);
  }

  function toggleQuote() {
    const q = quote();
    if (q) q.toggleAttribute('data-open');
    edited();
  }

  function removeQuote() {
    quoteSettled = true;
    const q = quote();
    if (q) q.remove();
    ensureParagraph();
    edited();
  }

  // A click on a control of the quote. The caret stays where it is.
  function onMouseDown(e) {
    const target = e.target.nodeType === 1 ? e.target : e.target.parentElement;
    if (target.closest('[data-fax-quote-toggle]')) {
      e.preventDefault();
      toggleQuote();
    } else if (target.closest('[data-fax-quote-remove]')) {
      e.preventDefault();
      removeQuote();
    }
  }

  // ---- Markdown input rules ----

  // Inline rules on the text before the caret, in one text node. Each rule
  // replaces the match in one edit, so one undo gives back the typed text.
  // The zero-width space after the new element keeps the next typed text
  // outside of it. The serializer removes it.
  const INLINE = [
    [/(^|[^*])\*\*\*([^*\s](?:[^*]*[^*\s])?)\*\*\*$/, 'em strong'],
    [/(^|[^*])\*\*([^*\s](?:[^*]*[^*\s])?)\*\*$/, 'strong'],
    [/(^|[^_\p{L}\p{N}])__([^_\s](?:[^_]*[^_\s])?)__$/u, 'strong'],
    [/(^|[^*])\*([^*\s](?:[^*]*[^*\s])?)\*$/, 'em'],
    [/(^|[^_\p{L}\p{N}])_([^_\s](?:[^_]*[^_\s])?)_$/u, 'em'],
    [/(^|[^`])`([^`]+)`$/, 'code'],
    [/(^|[^!])\[([^\]]+)\]\(([^)\s]+)\)$/, 'a'],
  ];

  function inlineRule() {
    const sel = getSelection();
    if (!sel.isCollapsed || sel.anchorNode.nodeType !== 3) return false;
    const node = sel.anchorNode;
    if (node.parentElement.closest('code, pre')) return false;
    const before = node.data.slice(0, sel.anchorOffset);
    const after = node.data.slice(sel.anchorOffset);
    for (const [re, tag] of INLINE) {
      const m = before.match(re);
      if (!m) continue;
      // A run of `_` in a word does not close, as in CommonMark.
      if (tag !== 'a' && /^[_\p{L}\p{N}]/u.test(after) && m[0].endsWith('_')) continue;
      const start = m.index + m[1].length;
      const range = document.createRange();
      range.setStart(node, start);
      range.setEnd(node, sel.anchorOffset);
      sel.removeAllRanges();
      sel.addRange(range);
      if (tag === 'code') {
        document.execCommand('insertHTML', false, `<code>${esc(m[2])}</code>\u200b`);
        return true;
      }
      // `insertHTML` splits a quote and copies its color into the text, so
      // the other rules use the format commands.
      document.execCommand('insertText', false, m[2] + '\u200b');
      const end = sel.anchorOffset - 1;
      range.setStart(sel.anchorNode, end - m[2].length);
      range.setEnd(sel.anchorNode, end);
      sel.removeAllRanges();
      sel.addRange(range);
      if (tag === 'a') {
        if (SAFE_HREF.test(href(m[3]))) document.execCommand('createLink', false, href(m[3]));
      } else {
        for (const t of tag.split(' ')) document.execCommand(t === 'em' ? 'italic' : 'bold');
      }
      sel.collapseToEnd();
      sel.modify('move', 'forward', 'character');
      return true;
    }
    return false;
  }

  // Block rules: a marker and a space at the start of a paragraph. A tag
  // name changes the paragraph with `formatBlock`. A list or a quote
  // replaces the paragraph with `insertHTML`: `insertUnorderedList` puts the
  // list inside the `<p>`, and the next paragraph then is inside it too.
  const BLOCKS = [
    ['#', 'h1'], ['##', 'h2'], ['###', 'h3'], ['```', 'pre'],
    ['-', ['<ul><li data-fax-caret>', '</li></ul>']],
    ['*', ['<ul><li data-fax-caret>', '</li></ul>']],
    ['1.', ['<ol><li data-fax-caret>', '</li></ol>']],
    ['>', ['<blockquote><p data-fax-caret>', '</p></blockquote>']],
  ];

  function blockRule() {
    const sel = getSelection();
    if (!sel.isCollapsed || sel.anchorNode.nodeType !== 3) return false;
    const node = sel.anchorNode;
    const blockEl = node.parentElement.closest('p, div:not(#doc)');
    if (!blockEl || blockEl.parentElement !== doc || blockEl.firstChild !== node) return false;
    const before = text(node.data.slice(0, sel.anchorOffset));
    const rule = BLOCKS.find(([marker]) => before === marker + ' ');
    if (!rule) return false;
    const range = document.createRange();
    if (typeof rule[1] === 'string') {
      range.setStart(node, 0);
      range.setEnd(node, sel.anchorOffset);
      sel.removeAllRanges();
      sel.addRange(range);
      document.execCommand('delete');
      document.execCommand('formatBlock', false, rule[1]);
      return true;
    }
    // The text after the marker goes into the new block.
    const rest = blockEl.cloneNode(true);
    rest.firstChild.data = rest.firstChild.data.slice(sel.anchorOffset);
    const inner = blocks([rest], false, true) || '<br>';
    range.selectNodeContents(blockEl);
    sel.removeAllRanges();
    sel.addRange(range);
    document.execCommand('insertHTML', false, rule[1][0] + inner + rule[1][1]);
    const target = doc.querySelector('[data-fax-caret]');
    if (target) {
      target.removeAttribute('data-fax-caret');
      caretTo(target, 0);
    }
    return true;
  }

  // Enter in an empty list item or quote paragraph ends the list or the
  // quote, with a new paragraph below it. WebKit only splits the block.
  function exitBlock(e) {
    const sel = getSelection();
    if (!sel.isCollapsed) return;
    const el = sel.anchorNode.nodeType === 1 ? sel.anchorNode : sel.anchorNode.parentElement;
    const item = el.closest('li, blockquote > p');
    if (!item || !blank(item)) return;
    const outer = item.tagName === 'LI' ? item.closest('ul, ol') : item.parentElement;
    if (outer.parentElement !== doc) return;
    e.preventDefault();
    item.remove();
    const p = document.createElement('p');
    p.appendChild(document.createElement('br'));
    outer.after(p);
    if (!outer.children.length) outer.remove();
    caretTo(p, 0);
    edited();
  }

  // ---- links ----

  function linkAt(range) {
    const node = range.startContainer;
    const el = node.nodeType === 1 ? node : node.parentElement;
    return el && el.closest('a');
  }

  function setLink(url) {
    if (!saved) return;
    doc.focus();
    const sel = getSelection();
    sel.removeAllRanges();
    sel.addRange(saved);
    const link = linkAt(saved);
    url = url.trim();
    if (link && saved.collapsed) {
      const range = document.createRange();
      range.selectNodeContents(link);
      sel.removeAllRanges();
      sel.addRange(range);
    }
    if (!url) {
      document.execCommand('unlink');
    } else if (!SAFE_HREF.test(href(url))) {
      // Not a link that a mail can have, such as `javascript:`.
    } else if (sel.isCollapsed) {
      // No selection and no link: the URL is the text of the link.
      document.execCommand('insertHTML', false, `<a href="${esc(url)}">${esc(url)}</a>\u200b`);
    } else {
      document.execCommand('createLink', false, url);
    }
    saved = null;
    edited();
  }

  // ---- keys ----

  // The app takes cmd-enter and cmd-shift-s before the page. The Edit menu
  // of the app takes cmd-a, cmd-c, cmd-x, cmd-v and cmd-z before the page,
  // and WebKit does them. The script does these commands itself for a key
  // that gets to the page.
  function onKey(e) {
    lastKey = { key: e.key, shiftKey: e.shiftKey, altKey: e.altKey, metaKey: e.metaKey };
    const cmd = e.metaKey;
    const key = e.key.toLowerCase();
    if (e.key === 'Escape') {
      e.preventDefault();
      post({ t: 'key', key: 'escape' });
      return;
    }
    if (cmd && key === 'k') {
      e.preventDefault();
      const sel = getSelection();
      saved = sel.rangeCount ? sel.getRangeAt(0).cloneRange() : null;
      const link = saved && linkAt(saved);
      post({ t: 'link', url: link ? link.getAttribute('href') : null });
      return;
    }
    const commands = { b: 'bold', i: 'italic', a: 'selectAll', c: 'copy', x: 'cut' };
    if (cmd && !e.shiftKey && commands[key]) {
      e.preventDefault();
      document.execCommand(commands[key]);
      return;
    }
    if (cmd && key === 'z') {
      e.preventDefault();
      document.execCommand(e.shiftKey ? 'redo' : 'undo');
      return;
    }
    if (cmd && key === 'v') {
      e.preventDefault();
      post({ t: 'key', key: 'paste' });
      return;
    }
    if (e.key === 'Enter' && !e.shiftKey && !cmd) return exitBlock(e);
    if (e.key === 'Tab') {
      e.preventDefault();
      const sel = getSelection();
      const el = sel.rangeCount &&
        (sel.anchorNode.nodeType === 1 ? sel.anchorNode : sel.anchorNode.parentElement);
      if (el && el.closest('li')) document.execCommand(e.shiftKey ? 'outdent' : 'indent');
      else post({ t: 'tab', delta: e.shiftKey ? -1 : 1 });
    }
  }

  // Select All fires `selectstart` on the document. WebKit selects nothing
  // when a closed quote is at the end: its visible bar cannot hold the end
  // of a selection. Then select up to the quote. A drag with the mouse can
  // also start on the document, so a pressed button keeps WebKit's way.
  let pointer = false;
  function onSelectStart(e) {
    const quote = doc.querySelector('[data-fax-quote]:not([data-open])');
    if (e.target !== doc || pointer || !quote) return;
    e.preventDefault();
    const range = document.createRange();
    range.setStart(doc, 0);
    range.setEndBefore(quote);
    const sel = getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
  }

  // A signature that the user emptied goes away, as after cmd-shift-s.
  // WebKit can leave a <br> in it, so CSS :empty does not find it.
  function dropEmptySignature() {
    const sig = signature();
    if (!sig || !blank(sig)) return;
    const caretIn = sig.contains(getSelection().anchorNode);
    sig.remove();
    settled = true;
    removed = true;
    const last = bodyNodes().pop();
    if (caretIn && last) caretTo(last, last.nodeType === 3 ? last.length : last.childNodes.length);
  }

  // Undo right after a change of the signature by the app gives back the old
  // signature, and else undoes the last edit. The old signature counts as
  // edited, so that the page sends its HTML. The Undo action of the Edit menu
  // and `onUndo` call it.
  function undo() {
    if (!sigUndo) {
      document.execCommand('undo');
      return;
    }
    const u = sigUndo;
    sigUndo = null;
    const sig = signature();
    if (sig) sig.remove();
    if (u.node) place(u.node);
    ({ removed, chosen } = u);
    original = null;
    ensureParagraph();
    edited();
  }

  // cmd-z that reaches the page, as without the Edit menu. This listener is
  // on the window, so it runs before `onKey`.
  function onUndo(e) {
    if (!sigUndo || !e.metaKey || e.shiftKey || e.key.toLowerCase() !== 'z') return;
    e.preventDefault();
    e.stopImmediatePropagation();
    undo();
  }

  function onInput(e) {
    sigUndo = null;
    if (e.inputType === 'insertText') {
      if (e.data === ' ') blockRule() || inlineRule();
      else inlineRule();
    }
    dropEmptySignature();
    ensureParagraph();
    edited();
  }

  // AppKit gives a key that it cannot interpret as text: the character of
  // the key. Delete is U+007F, which WebKit changes to U+0008, and the
  // arrow keys, Forward Delete, Home, End, Page Up and Page Down are in
  // U+F700 to U+F7FF, the range that Apple keeps for function keys. Such
  // text is one character. U+F8FF is the Apple logo, which a user types
  // with Option-Shift-K. The script does the function of the key, and
  // drops the other characters of these ranges and the control characters
  // other than tab and line break.
  //
  // The text has no modifiers. A keydown of the same key just before it
  // gives them: Shift extends the selection, Option moves by word, Command
  // to the line or document boundary. Without that keydown, the key moves
  // without them.
  const keys = {
    0x7f: 'Backspace', 0x08: 'Backspace', 0xf728: 'Delete',
    0xf700: 'ArrowUp', 0xf701: 'ArrowDown', 0xf702: 'ArrowLeft', 0xf703: 'ArrowRight',
    0xf729: 'Home', 0xf72b: 'End', 0xf72c: 'PageUp', 0xf72d: 'PageDown',
  };
  let lastKey = null;

  function keyAction(key, m) {
    const sel = getSelection();
    const unit = m.metaKey ? 'lineboundary' : m.altKey ? 'word' : 'character';
    const extend = m.shiftKey ? 'extend' : 'move';
    switch (key) {
      // Through the delete commands of a real key, so the input rules, the
      // signature, the quote and undo see a normal edit.
      case 'Backspace':
      case 'Delete':
        if (unit !== 'character' && sel.isCollapsed) {
          sel.modify('extend', key === 'Delete' ? 'forward' : 'backward', unit);
        }
        document.execCommand(key === 'Delete' ? 'forwardDelete' : 'delete');
        break;
      case 'ArrowLeft': sel.modify(extend, 'backward', unit); break;
      case 'ArrowRight': sel.modify(extend, 'forward', unit); break;
      case 'ArrowUp':
        sel.modify(extend, 'backward', m.metaKey ? 'documentboundary' : m.altKey ? 'paragraphboundary' : 'line');
        break;
      case 'ArrowDown':
        sel.modify(extend, 'forward', m.metaKey ? 'documentboundary' : m.altKey ? 'paragraphboundary' : 'line');
        break;
      case 'Home': sel.modify(extend, 'backward', 'lineboundary'); break;
      case 'End': sel.modify(extend, 'forward', 'lineboundary'); break;
      case 'PageUp': document.scrollingElement.scrollBy(0, -innerHeight); break;
      case 'PageDown': document.scrollingElement.scrollBy(0, innerHeight); break;
    }
  }

  function onBeforeInput(e) {
    if (e.inputType !== 'insertText' || !e.data || e.data.length !== 1) return;
    const c = e.data.charCodeAt(0);
    const control = c < 0x20 && c !== 0x09 && c !== 0x0a && c !== 0x0d;
    if (!control && c !== 0x7f && (c < 0xf700 || c > 0xf7ff)) return;
    e.preventDefault();
    const key = keys[c];
    const down = lastKey && lastKey.key === key ? lastKey : {};
    lastKey = null;
    if (key) keyAction(key, down);
  }

  // Pasted HTML keeps its structure and loses its styles. Plain text keeps
  // its line breaks.
  function paste(html, plain) {
    if (html) {
      const clean_ = blocks(clean(parse(html)).childNodes, false, false);
      if (clean_) document.execCommand('insertHTML', false, clean_);
    } else if (plain) {
      document.execCommand('insertText', false, plain);
    }
    ensureParagraph();
    edited();
  }

  // A paste or a drop that WebKit starts itself, such as from the context
  // menu, goes through the same clean step. A file never goes into the
  // page, also not as its `file:` URL: the app attaches dropped files.
  function onTransfer(data, e) {
    e.preventDefault();
    if (!data) return;
    const plain = data.getData('text/plain');
    const file = /^\s*file:/i;
    if ([...data.types].includes('Files') || file.test(plain) ||
      file.test(data.getData('text/uri-list'))) return;
    paste(data.getData('text/html'), plain);
  }

  // ---- start ----

  document.addEventListener('DOMContentLoaded', () => {
    doc = document.getElementById('doc');
    document.execCommand('defaultParagraphSeparator', false, 'p');
    ensureParagraph();
    window.addEventListener('keydown', onUndo, true);
    doc.addEventListener('keydown', onKey);
    doc.addEventListener('beforeinput', onBeforeInput);
    doc.addEventListener('input', onInput);
    doc.addEventListener('mousedown', onMouseDown);
    doc.addEventListener('selectstart', onSelectStart);
    document.addEventListener('mousedown', () => { pointer = true; });
    document.addEventListener('mouseup', () => { pointer = false; });
    doc.addEventListener('paste', (e) => onTransfer(e.clipboardData, e));
    doc.addEventListener('drop', (e) => onTransfer(e.dataTransfer, e));
    doc.addEventListener('focus', () => post({ t: 'focus', on: true }));
    doc.addEventListener('blur', () => post({ t: 'focus', on: false }));
    new ResizeObserver(changed).observe(doc);
    changed();
    post({ t: 'ready' });
  });

  const style = document.createElement('style');
  window.fax = {
    // The colors and sizes of the app: custom properties on `:root`.
    style(css, dark) {
      style.textContent = css;
      if (!style.isConnected) document.head.appendChild(style);
      document.documentElement.classList.toggle('dark', dark);
      changed();
    },
    // A signature that arrives after the editor opened. It goes at the end
    // of the document, but not after the user removed it.
    setSignature(html, key) {
      if (settled) return;
      settled = true;
      addSignature(html, key);
      changed();
    },
    // Put the signature below the quote, or above it.
    setBelow(on) {
      below = on;
      const sig = signature();
      if (sig) place(sig);
    },
    // The quote of a reply or a forward. It goes at the end, but not after
    // the user removed it.
    setQuote(head, html, forward) {
      if (quoteSettled) return;
      quoteSettled = true;
      addQuote(head, html, forward);
      changed();
    },
    toggleQuote,
    removeQuote,
    undo,
    // A choice in the signature menu: the signature (or null for none)
    // replaces the signature block. A change of the From address keeps it.
    chooseSignature(html, key) {
      replaceSignature(html, key);
      chosen = true;
    },
    // cmd-shift-s: remove the signature. Without one, put back the default
    // signature `html` (or nothing when it is null). Before the signature
    // arrived, it only removes: the signature does not come.
    toggleSignature(html, key) {
      if (signature()) replaceSignature(null, null);
      else if (!settled) settled = removed = true;
      else if (html !== null) replaceSignature(html, key);
      chosen = false;
    },
    // The message has another default signature, as after a change of the
    // From address. It (or null for none) replaces the signature when the
    // user did not edit it or choose it in the menu. A signature that the
    // user edited stays, and is sent as edited. A signature that the user
    // removed does not come back.
    swapSignature(html, key) {
      const sig = signature();
      settled = true;
      sigUndo = null;
      if (removed || chosen || (sig && sig.innerHTML !== original)) {
        original = null;
      } else {
        if (sig) sig.remove();
        original = null;
        if (html !== null) addSignature(html, key);
      }
      ensureParagraph();
      changed();
    },
    // A saved draft: the body, the signature as the draft has it (or null for
    // none), and the quote (or null for none). The body is hostile input, as a
    // paste: it goes through the same clean step. A signature of the account
    // does not come after this.
    openDraft(body, sig, key, head, quoteHtml, forward, open) {
      doc.replaceChildren();
      saved = null;
      original = null;
      settled = true;
      removed = false;
      chosen = false;
      sigUndo = null;
      quoteSettled = true;
      const parsed = parse(blocks(clean(parse(body)).childNodes, false, false));
      doc.append(...parsed.childNodes);
      if (sig !== null) addSignature(sig, key);
      if (head !== null) {
        addQuote(head, quoteHtml, forward);
        quote().toggleAttribute('data-open', open);
      }
      ensureParagraph();
      changed();
    },
    // An empty document, with the signature if `html` is not null.
    reset(html, key) {
      doc.replaceChildren();
      settled = false;
      removed = false;
      chosen = false;
      sigUndo = null;
      quoteSettled = false;
      original = null;
      saved = null;
      if (html !== null) this.setSignature(html, key);
      ensureParagraph();
      changed();
    },
    focus() {
      doc.focus();
      const sel = getSelection();
      if (!sel.rangeCount || !doc.contains(sel.anchorNode)) caretTo(bodyNodes()[0], 0);
    },
    setLink,
    paste,
    // A template, as a paste of its HTML at the caret. When the caret is not
    // in the body, such as in the signature or the quote, the template goes
    // into a new paragraph at the end of the body.
    insert(html) {
      doc.focus();
      const sel = getSelection();
      const node = sel.rangeCount ? sel.anchorNode : null;
      if (!node || !bodyNodes().some((n) => n === node || n.contains(node))) {
        ensureParagraph();
        const last = bodyNodes().pop();
        if (blank(last)) {
          caretTo(last, 0);
        } else {
          caretTo(last, last.nodeType === 3 ? last.length : last.childNodes.length);
          document.execCommand('insertParagraph');
        }
      }
      paste(html, '');
    },
    output,
    send() { post(output()); },
    // A link supplies plain text. Keep the signature and report no edit.
    setPlainBody(text) {
      bodyNodes().forEach((node) => node.remove());
      const paragraph = document.createElement('p');
      text.split('\n').forEach((line, i) => {
        if (i) paragraph.append(document.createElement('br'));
        paragraph.append(line);
      });
      if (!text || text.endsWith('\n')) paragraph.append(document.createElement('br'));
      doc.insertBefore(paragraph, signature() || quote());
      changed();
    },
    // The scenes use the functions below.
    setBody(html) {
      bodyNodes().forEach((n) => n.remove());
      const parsed = parse(blocks(clean(parse(html)).childNodes, false, false));
      const anchor = signature() || quote();
      [...parsed.childNodes].forEach((n) => doc.insertBefore(n, anchor));
      ensureParagraph();
      changed();
    },
    typeText(s) {
      for (const ch of s) document.execCommand('insertText', false, ch);
    },
    // A key as GPUI names it, such as `cmd-shift-z` or `enter`. The page
    // handles it as a real key, and does the default action of the keys
    // that the scenes use.
    key(mods, key) {
      const names = { enter: 'Enter', escape: 'Escape', tab: 'Tab', backspace: 'Backspace',
        left: 'ArrowLeft', right: 'ArrowRight', up: 'ArrowUp', down: 'ArrowDown' };
      const e = new KeyboardEvent('keydown', {
        key: names[key] || key, metaKey: mods.includes('cmd'), shiftKey: mods.includes('shift'),
        altKey: mods.includes('alt'), cancelable: true,
      });
      onKey(e);
      if (e.defaultPrevented) return;
      const sel = getSelection();
      const extend = e.shiftKey ? 'extend' : 'move';
      const unit = e.metaKey ? 'lineboundary' : e.altKey ? 'word' : 'character';
      switch (key) {
        case 'enter':
          document.execCommand(e.shiftKey ? 'insertLineBreak' : 'insertParagraph');
          break;
        case 'backspace': document.execCommand('delete'); break;
        case 'left': sel.modify(extend, 'backward', unit); break;
        case 'right': sel.modify(extend, 'forward', unit); break;
        case 'up': sel.modify(extend, 'backward', e.metaKey ? 'documentboundary' : 'line'); break;
        case 'down': sel.modify(extend, 'forward', e.metaKey ? 'documentboundary' : 'line'); break;
      }
    },
    scroll(fraction) {
      const max = document.scrollingElement.scrollHeight - innerHeight;
      document.scrollingElement.scrollTop = max * fraction;
    },
  };
})();
