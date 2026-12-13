import { test } from 'node:test';
import assert from 'node:assert/strict';

import { commandBanner } from './command-result.ts';

test('a plain success is an ok banner with the message', () => {
    assert.deepEqual(commandBanner({ message: 'ok' }), { kind: 'ok', message: 'ok' });
    assert.deepEqual(commandBanner(null), { kind: 'ok', message: 'Done' });
});

test('runCommand shows the warning when the result has one', () => {
    const banner = commandBanner({ message: 'ok', warning: 'W' });
    assert.equal(banner.kind, 'warn');
    assert.match(banner.message, /W/);
});
