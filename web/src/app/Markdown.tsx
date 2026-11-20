import { Fragment, createElement, memo, type ReactNode } from "react";
import { marked, type MarkedToken, type Token } from "marked";

// Marked escapes these characters for HTML output. React escapes them at render time.
function text(value: string) {
  const entities: Record<string, string> = {
    amp: "&",
    lt: "<",
    gt: ">",
    quot: '"',
    "#39": "'",
    apos: "'",
    nbsp: "\u00a0",
  };
  return value.replace(
    /&(amp|lt|gt|quot|#39|apos|nbsp|#\d+|#x[\da-f]+);/gi,
    (match, name: string) => {
      if (name in entities) return entities[name];
      const n = name.startsWith("#x")
        ? parseInt(name.slice(2), 16)
        : Number(name.slice(1));
      return n > 0 && n <= 0x10ffff ? String.fromCodePoint(n) : match;
    },
  );
}

function nodes(tokens: Token[]): ReactNode {
  return tokens.map((token, index) => (
    <Fragment key={index}>{render(token as MarkedToken)}</Fragment>
  ));
}

function render(t: MarkedToken): ReactNode {
  switch (t.type) {
    case "heading":
      return createElement(`h${t.depth}`, null, nodes(t.tokens));
    case "paragraph":
      return <p>{nodes(t.tokens)}</p>;
    case "text":
      return "tokens" in t && t.tokens ? nodes(t.tokens) : text(t.text);
    case "escape":
      return text(t.text);
    case "html":
      return t.raw;
    case "codespan":
      return <code>{text(t.text)}</code>;
    case "code":
      return (
        <pre>
          <code>{t.text}</code>
        </pre>
      );
    case "strong":
      return <strong>{nodes(t.tokens)}</strong>;
    case "em":
      return <em>{nodes(t.tokens)}</em>;
    case "del":
      return <del>{nodes(t.tokens)}</del>;
    case "br":
      return <br />;
    case "hr":
      return <hr />;
    case "blockquote":
      return <blockquote>{nodes(t.tokens)}</blockquote>;
    case "list":
      return t.ordered ? (
        <ol start={Number(t.start)}>{nodes(t.items)}</ol>
      ) : (
        <ul>{nodes(t.items)}</ul>
      );
    case "list_item":
      return (
        <li>
          {t.task && <input type="checkbox" checked={!!t.checked} disabled />}
          {nodes(t.tokens)}
        </li>
      );
    case "table":
      return (
        <div className="md-table">
          <table>
            <thead>
              <tr>
                {t.header.map((c, i) => (
                  <th key={i} style={{ textAlign: c.align || undefined }}>
                    {nodes(c.tokens)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {t.rows.map((row, i) => (
                <tr key={i}>
                  {row.map((c, j) => (
                    <td key={j} style={{ textAlign: c.align || undefined }}>
                      {nodes(c.tokens)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "link":
    case "image": {
      const href = text(t.href);
      const label = t.type === "link" ? nodes(t.tokens) : text(t.text);
      if (/^file:\/\/|^\/work\//i.test(href)) {
        const line = href.match(/#(L\d+(?:-L?\d+)?)$/i)?.[1];
        return (
          <code className="md-file" title={href}>
            {label}
            {line && <small> {line.replace(/-L/i, "–L")}</small>}
          </code>
        );
      }
      if (/^https?:\/\//i.test(href)) {
        return t.type === "image" ? (
          <img
            src={href}
            alt={text(t.text)}
            loading="lazy"
            referrerPolicy="no-referrer"
          />
        ) : (
          <a
            href={href}
            title={t.title || undefined}
            target="_blank"
            rel="noopener noreferrer"
          >
            {label}
          </a>
        );
      }
      if (t.type === "link" && /^mailto:/i.test(href))
        return <a href={href}>{label}</a>;
      return label;
    }
    default:
      return null;
  }
}

export const Markdown = memo(function Markdown({ source }: { source: string }) {
  return (
    <div className="chat-markdown">
      {nodes(marked.lexer(source, { gfm: true }))}
    </div>
  );
});
