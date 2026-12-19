import ReactMarkdown, { type Components } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { splitFrontMatter } from '../lib/repositoryResourceContent';
import './FileMarkdown.css';

const REMARK_PLUGINS = [remarkGfm];

// Files can contain arbitrary HTML, links and remote images. Keep raw HTML
// disabled, show image captions locally and only allow explicit web links.
const MARKDOWN_COMPONENTS: Components = {
  a: ({ href, children }) => (
    href && /^https?:\/\//i.test(href)
      ? <a href={href} target="_blank" rel="noopener noreferrer">{children}</a>
      : <span>{children}</span>
  ),
  img: ({ alt }) => <span>{alt}</span>,
};

export function FileMarkdown({ text }: { text: string }) {
  const { header, body } = splitFrontMatter(text);
  return (
    <div className="rr-markdown" data-testid="content-rendered">
      {header !== null && <pre className="rr-code">{header}</pre>}
      <ReactMarkdown remarkPlugins={REMARK_PLUGINS} components={MARKDOWN_COMPONENTS}>{body}</ReactMarkdown>
    </div>
  );
}
