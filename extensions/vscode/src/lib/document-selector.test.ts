import * as fs from 'fs';
import * as path from 'path';

import { DOCUMENT_SELECTOR } from './document-selector';

const REPO = path.resolve(__dirname, '../../../..');

describe('DOCUMENT_SELECTOR', () => {
    // lid-lsp reads `"spec_ids"` arrays in JSON eval files as citations.
    test('sends JSON files to the server', () => {
        expect(DOCUMENT_SELECTOR).toContainEqual({ scheme: 'file', language: 'json' });
    });

    // lid-lsp counts YAML under an `evals` directory as tests.
    test('sends YAML eval cases to the server', () => {
        expect(DOCUMENT_SELECTOR).toContainEqual({
            scheme: 'file',
            pattern: '**/evals/**/*.{yaml,yml}',
        });
    });
});

describe('IntelliJ plugin.xml', () => {
    test('maps JSON files to the server', () => {
        const xml = fs.readFileSync(
            path.join(REPO, 'extensions/intellij/src/main/resources/META-INF/plugin.xml'),
            'utf8',
        );
        const patterns = [...xml.matchAll(/<fileNamePatternMapping\s+patterns="([^"]*)"/g)]
            .flatMap((m) => m[1].split(';'));
        expect(patterns).toContain('*.json');
    });
});
