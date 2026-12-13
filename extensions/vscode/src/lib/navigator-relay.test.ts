import { relay, type RelayClient, SERVER_NOT_RUNNING, SERVER_UNSUPPORTED, syncMessage } from './navigator-relay';

function fakeClient(running: boolean, answer: () => Promise<unknown>): RelayClient & { calls: string[] } {
    const calls: string[] = [];
    return {
        calls,
        isRunning: () => running,
        sendRequest: (method: string) => {
            calls.push(method);
            return answer();
        },
    };
}

describe('relay', () => {
    test('rejects a method outside the allowlist without asking the server', async () => {
        const client = fakeClient(true, () => Promise.resolve({}));
        const msg = await relay(1, 'lid/other', {}, client);
        expect(msg).toEqual({ type: 'lspError', id: 1, message: 'LID Navigator: lid/other is not allowed' });
        expect(client.calls).toEqual([]);
    });

    test('reports a stopped or missing client', async () => {
        const client = fakeClient(false, () => Promise.resolve({}));
        expect(await relay(2, 'lid/graph', {}, client)).toEqual({ type: 'lspError', id: 2, message: SERVER_NOT_RUNNING });
        expect(client.calls).toEqual([]);
        expect(await relay(3, 'lid/graph', {}, undefined)).toEqual({ type: 'lspError', id: 3, message: SERVER_NOT_RUNNING });
    });

    test('relays the server answer, null for none', async () => {
        const client = fakeClient(true, () => Promise.resolve({ nodes: [] }));
        expect(await relay(4, 'lid/graph', {}, client)).toEqual({ type: 'lspResult', id: 4, result: { nodes: [] } });
        const empty = fakeClient(true, () => Promise.resolve(undefined));
        expect(await relay(5, 'workspace/executeCommand', {}, empty)).toEqual({ type: 'lspResult', id: 5, result: null });
        expect(empty.calls).toEqual(['workspace/executeCommand']);
    });

    test('relays a rejected edit as lspError with the server message', async () => {
        const client = fakeClient(true, () => Promise.reject(new Error('bad id')));
        expect(await relay(6, 'workspace/executeCommand', {}, client)).toEqual({ type: 'lspError', id: 6, message: 'bad id' });
    });
});

describe('syncMessage', () => {
    const v1 = { capabilities: { experimental: { lidNavigator: { version: 1 } } } };

    test('waits while the client is starting', () => {
        expect(syncMessage({ starting: true, running: false, initializeResult: undefined })).toBeUndefined();
    });

    test('says the server is not running', () => {
        expect(syncMessage(undefined)).toEqual({ type: 'serverUnavailable', message: SERVER_NOT_RUNNING });
        expect(syncMessage({ starting: false, running: false, initializeResult: v1 }))
            .toEqual({ type: 'serverUnavailable', message: SERVER_NOT_RUNNING });
    });

    test('says a server without lidNavigator version 1 is unsupported', () => {
        expect(syncMessage({ starting: false, running: true, initializeResult: { capabilities: {} } }))
            .toEqual({ type: 'serverUnavailable', message: SERVER_UNSUPPORTED });
    });

    test('tells a supported page to fetch the graph', () => {
        expect(syncMessage({ starting: false, running: true, initializeResult: v1 })).toEqual({ type: 'graphChanged' });
    });
});
