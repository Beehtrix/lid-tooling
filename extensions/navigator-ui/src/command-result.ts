import type { CommandResult } from './protocol';

export interface Banner {
    kind: 'ok' | 'warn';
    message: string;
}

/** The banner for a command the server answered with success. */
export function commandBanner(result: CommandResult | null): Banner {
    const message = result?.message ?? 'Done';
    return result?.warning
        ? { kind: 'warn', message: `${message}: ${result.warning}` }
        : { kind: 'ok', message };
}
