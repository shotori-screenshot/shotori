// mdBook passes the chapter tree on stdin. Render once, including for print
// and file:// readers. No client-side TeX parser or third-party requests.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import katex from "katex";

if (process.argv[2] === "supports") {
    process.exit(process.argv[3] === "html" ? 0 : 1);
}

function figure(kind, source) {
    if (kind === "math") {
        const math = katex.renderToString(source, {
            displayMode: true, output: "mathml", throwOnError: true, strict: "error",
        });
        return `<div class="equation">${math.replaceAll("\n", " ")}</div>`;
    }
    // Isolate SVG IDs across diagrams and keep SVG markup out of search.
    const caption = source.split("\n")[0].match(/^# (.+)$/)?.[1]?.trim();
    if (!caption) throw new Error("Start a D2 block with a # description for screen readers");
    const alt = caption.replaceAll("&", "&amp;").replaceAll('"', "&quot;").replaceAll("<", "&lt;");
    const svg = execFileSync("d2", [
        "--allow-local-files=false", "--theme", "3", "--pad", "24", "-", "-",
    ], { input: source, timeout: 15000, maxBuffer: 4 * 1024 * 1024 });
    return `<figure class="diagram"><img alt="${alt}" src="data:image/svg+xml;base64,${svg.toString("base64")}"></figure>`;
}

function render(items) {
    for (const { Chapter: chapter } of items) {
        if (!chapter) continue;
        const lines = chapter.content.split("\n");
        for (let i = 0; i < lines.length; i++) {
            const match = lines[i].match(/^`{3}(d2|math)\s*$/);
            if (!match) continue;
            const end = lines.indexOf("```", i + 1);
            try {
                if (end < 0) throw new Error("Unclosed figure fence");
                const source = lines.slice(i + 1, end).join("\n");
                if (!source.trim()) throw new Error("Empty figure");
                lines[i] = figure(match[1], source);
                lines.fill("", i + 1, end + 1);
                i = end;
            } catch (error) {
                throw new Error(`${chapter.path}:${i + 1}: ${error.message}`);
            }
        }
        chapter.content = lines.join("\n");
        render(chapter.sub_items);
    }
}

const [, book] = JSON.parse(readFileSync(0, "utf8"));
render(book.items);
process.stdout.write(JSON.stringify(book));
