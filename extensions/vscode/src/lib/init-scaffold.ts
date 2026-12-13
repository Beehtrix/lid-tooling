// The files VS Code's "LID: Initialize Project" scaffolds, the same layout
// `lidc init` writes. Pure apart from the injected file operations, so it is
// tested without VS Code.

export interface ScaffoldFile {
    /** Path relative to the workspace root, `/`-separated. */
    rel: string;
    text: string;
}

/** lid-core's segment-ID grammar (`SEGMENT_ID_PATTERN` in crates/lid-core/src/model/ids.rs). */
const SEGMENT_ID = /^[a-z]([a-z0-9-]*[a-z0-9])?$/;

/** The init prompt's check of a segment name: `undefined` when valid, else the message to show. */
export function validateSegmentName(v: string): string | undefined {
    return SEGMENT_ID.test(v.trim())
        ? undefined
        : 'Start with a lowercase letter; then lowercase letters, digits and hyphens, not ending with a hyphen';
}

/** index.yaml, the arrow doc whose References point at the intent files, and the intent files. */
export function scaffoldFiles(seg: string): ScaffoldFile[] {
    const intentPrefix = `docs/intent/${seg}/${seg}`;
    return [
        {
            rel: 'docs/arrows/index.yaml',
            text: `schema_version: 2\narrows:\n  ${seg}:\n    status: UNMAPPED\n    detail: ${seg}/overview.md\n`,
        },
        {
            rel: `docs/arrows/${seg}/overview.md`,
            text:
                `# ${seg.replace(/-/g, ' ')}\n\n## Overview\n\n<!-- Describe the ${seg} segment here. -->\n\n` +
                `## References\n\n### LLD\n- \`${intentPrefix}-design.md\`\n\n### EARS\n- \`${intentPrefix}-specs.md\`\n`,
        },
        {
            rel: `${intentPrefix}-specs.md`,
            text: `---\nprefix: ${seg.toUpperCase()}\n---\n\n# ${seg} specs\n`,
        },
        {
            rel: `${intentPrefix}-design.md`,
            text:
                `# ${seg} design\n\n## Overview\n\n<!-- Describe the design for ${seg} here. -->\n\n` +
                `## Decisions & Alternatives\n\n| Decision | Chosen | Alternatives | Rationale |\n| --- | --- | --- | --- |\n`,
        },
    ];
}

export interface ScaffoldFs {
    exists(rel: string): Promise<boolean>;
    mkdir(rel: string): Promise<void>;
    write(rel: string, text: string): Promise<void>;
}

export interface ScaffoldResult {
    created: string[];
    kept: string[];
}

/** Write the scaffold for `seg`, keeping any file that already exists, as `lidc init` does. */
export async function writeScaffold(fs: ScaffoldFs, seg: string): Promise<ScaffoldResult> {
    const result: ScaffoldResult = { created: [], kept: [] };
    await fs.mkdir(`docs/arrows/${seg}`);
    await fs.mkdir(`docs/intent/${seg}`);
    // index.yaml last, so an interrupted run is not mistaken for a finished project.
    const files = scaffoldFiles(seg);
    for (const f of [...files.slice(1), files[0]]) {
        if (await fs.exists(f.rel)) {
            result.kept.push(f.rel);
            continue;
        }
        await fs.write(f.rel, f.text);
        result.created.push(f.rel);
    }
    return result;
}
