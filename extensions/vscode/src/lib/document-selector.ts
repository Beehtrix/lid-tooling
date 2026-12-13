import { CODE_PATTERN } from './code-extensions';

/** One entry of the language client's document selector. */
export interface FileFilter {
    readonly scheme: 'file';
    readonly language?: string;
    readonly pattern?: string;
}

/** The documents the extension sends to `lid-lsp`. */
export const DOCUMENT_SELECTOR: readonly FileFilter[] = [
    // Languages that carry `@spec` citations. These also catch
    // extensions outside CODE_EXTENSIONS that VS Code maps to them
    // (`.cc`, `.pyi`, …); the server ignores files without citations.
    { scheme: 'file', language: 'rust' },
    { scheme: 'file', language: 'typescript' },
    { scheme: 'file', language: 'typescriptreact' },
    { scheme: 'file', language: 'javascript' },
    { scheme: 'file', language: 'javascriptreact' },
    { scheme: 'file', language: 'python' },
    { scheme: 'file', language: 'go' },
    { scheme: 'file', language: 'java' },
    { scheme: 'file', language: 'scala' },
    { scheme: 'file', language: 'csharp' },
    { scheme: 'file', language: 'ruby' },
    { scheme: 'file', language: 'cpp' },
    { scheme: 'file', language: 'c' },
    // Every extension `lidc` counts as code, whatever language ID the
    // file has (none, plain text, or one another extension sets).
    // Mirrors `comment_syntax_for` in crates/lid-core/src/parse/source.rs;
    // code-extensions.test.ts checks the two agree.
    { scheme: 'file', pattern: CODE_PATTERN },
    // YAML eval cases, which `lidc` counts as tests.
    { scheme: 'file', pattern: '**/evals/**/*.{yaml,yml}' },
    // JSON eval files cite specs through `"spec_ids"` arrays.
    { scheme: 'file', language: 'json' },
    // LID artifact files.
    { scheme: 'file', pattern: '**/docs/intent/**/*.md' },
    { scheme: 'file', pattern: '**/docs/arrows/**/*.md' },
    { scheme: 'file', pattern: '**/docs/arrows/index.yaml' },
    { scheme: 'file', pattern: '**/docs/high-level-design.md' },
];
