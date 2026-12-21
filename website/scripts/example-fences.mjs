import { markdownToMdast, mdxToMdast } from 'satteri';

// Use the same Markdown/MDX parser as Astro. Positions track the original
// document, including frontmatter; nested blocks come from the syntax tree.
export function carrotFences(markdown, { mdx = false } = {}) {
    const parse = mdx ? mdxToMdast : markdownToMdast;
    const tree = parse(markdown, { features: { frontmatter: true, gfm: true } });
    const blocks = [];
    function visit(node) {
        if (node.type === 'code' && node.lang === 'carrot') {
            blocks.push({ source: node.value, info: node.meta ?? '', line: node.position.start.line });
        }
        for (const child of node.children ?? []) visit(child);
    }
    visit(tree);
    return blocks;
}
