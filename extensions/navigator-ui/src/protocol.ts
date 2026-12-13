// The two contracts the page depends on.
//
// 1. The graph `lid-lsp` returns for `lid/graph` (lid_core::navigator::Graph).
//    Additive fields keep `version`; renames and removals bump it.
// 2. The envelope the page and its host exchange. The host only relays: it
//    forwards `lsp` messages to the language server and answers with
//    `lspResult` / `lspError`, so it never learns the Navigator's operations.

// ── Graph (lid/graph result) ─────────────────────────────────────────────────

export interface SpecCounts {
    implemented: number;
    open: number;
    deferred: number;
}

export interface SpecItem {
    marker: 'done' | 'open' | 'deferred';
    id: string;
    text: string;
    /** 1-based line in the spec file. */
    line: number;
}

export interface GraphNode {
    id: string;
    label: string;
    status: string;
    next?: string;
    drift?: string;
    sampled?: string;
    audited?: string;
    /** Present only when the segment has a spec file. */
    specs?: SpecCounts;
    specItems?: SpecItem[];
    /** Absolute paths, present only when the file exists. */
    specFile?: string;
    lldFile?: string;
    arrowDoc?: string;
    specPrefix?: string;
    children?: string[];
    parent?: string;
    decisionDocs?: string[];
}

export interface GraphEdge {
    source: string;
    target: string;
    kind: 'blocks' | 'child';
}

export interface Graph {
    version: number;
    /** Every status a segment can have, in declaration order. */
    statuses: string[];
    nodes: GraphNode[];
    edges: GraphEdge[];
    clusters: Record<string, string[]>;
}

// ── Commands (workspace/executeCommand) ──────────────────────────────────────

export type SpecStatus = 'open' | 'implemented' | 'deferred';
export type ConnectionKind = 'blocks' | 'blockedBy' | 'children' | 'parent';

/** Each command takes one object argument; success returns `{ message }`. */
export interface Commands {
    'lid.navigator.addSegment': {
        segmentId: string;
        status: string;
        detail: string;
        blocks: string[];
        children: string[];
        specPrefix?: string;
        parent?: string;
    };
    /** An empty `next` or `drift` clears the field. */
    'lid.navigator.updateSegment': { segmentId: string; status?: string; next?: string; drift?: string };
    'lid.navigator.removeConnection': { kind: ConnectionKind; segmentId: string; target: string };
    'lid.navigator.addSpec': { segmentId: string; specId: string; text: string };
    'lid.navigator.setSpecStatus': { specId: string; status: SpecStatus };
}

export interface CommandResult {
    message: string;
    /** The edit landed, but something after it failed (a reload). */
    warning?: string;
}

// ── Bridge envelope ──────────────────────────────────────────────────────────

/** The only methods a host forwards to the language server. */
export type LspMethod = 'lid/graph' | 'workspace/executeCommand';

export type PageToHost =
    | { type: 'lsp'; id: number; method: LspMethod; params: unknown }
    | { type: 'openFile'; path: string; line?: number }
    | { type: 'ready' };

export type HostToPage =
    | { type: 'lspResult'; id: number; result: unknown }
    | { type: 'lspError'; id: number; message: string }
    | { type: 'graphChanged' }
    | { type: 'serverUnavailable'; message: string };
