// Smoke test: run all bundled modules under Node, compare output against
// what `leighc run` produced. Catches drift between the Rust + JS runtimes.

import { readFile } from 'node:fs/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));

// shim fetch for local files
globalThis.fetch = async (url) => {
    // Accept either a URL or a relative path
    let p;
    if (url.startsWith('file://')) {
        p = fileURLToPath(url);
    } else if (url.startsWith('http')) {
        throw new Error('only file fetches in smoke test');
    } else {
        p = join(here, url);
    }
    const buf = await readFile(p);
    return {
        async arrayBuffer() { return buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength); },
        async json() { return JSON.parse(buf.toString('utf8')); },
    };
};

const { runLeighWasm } = await import(pathToFileURL(join(here, 'runtime.js')).href);

const cases = [
    {
        name: 'hello',
        expect: ['String { value: "world" }'],
    },
    {
        name: 'node',
        expectLineCount: 3,
        check: (lines) => lines[0] === '3' && lines[1] === '4',
    },
    {
        name: 'nested',
        expectLineCount: 4,
        check: (lines) => lines[0] === lines[2] && lines[1] === lines[3],
    },
    {
        name: 'mutate',
        expectLineCount: 4,
        check: (lines) => lines[0] !== lines[2] && lines[1] !== lines[3],
    },
    {
        name: 'string',
        expectLineCount: 3,
        check: (lines) => lines[0] === 'hello world',
    },
    {
        name: 'display',
        expect: [
            'Person { name: "Ada", age: 36 }',
            'Pair { a: Person { name: "Ada", age: 36 }, b: Person { name: "Linus", age: 54 } }',
        ],
    },
    {
        name: 'positional',
        expectLineCount: 3,
        check: (lines) =>
            lines[0] === 'Counter { value: 42 }' &&
            lines[1] === '42' &&
            /^-?\d+$/.test(lines[2]),
    },
    {
        name: 'list',
        expectLineCount: 6,
        check: (lines) =>
            lines[0] === '3' &&
            lines[1] === '1' &&
            lines[2] === '3' &&
            lines[3] === 'Numbers[Integer { value: 1 }, Integer { value: 2 }, Integer { value: 3 }]' &&
            lines[4] === lines[5],
    },
    {
        name: 'showcase',
        check: (lines) => lines.length > 30,
    },
];

let pass = 0;
let fail = 0;

for (const c of cases) {
    const lines = [];
    try {
        await runLeighWasm({
            wasmUrl: `${c.name}.wasm`,
            layoutsUrl: `${c.name}.layouts.json`,
            onLine: (l) => lines.push(l),
        });
    } catch (e) {
        console.log(`FAIL ${c.name}: ${e.message || e}`);
        fail += 1;
        continue;
    }

    let ok = true;
    if (c.expect) {
        ok = c.expect.length === lines.length && c.expect.every((e, i) => e === lines[i]);
    }
    if (ok && c.expectLineCount !== undefined) {
        ok = lines.length === c.expectLineCount;
    }
    if (ok && c.check) {
        ok = c.check(lines);
    }

    if (ok) {
        console.log(`PASS ${c.name}`);
        pass += 1;
    } else {
        console.log(`FAIL ${c.name}`);
        console.log('  output:');
        for (const l of lines) console.log(`    ${l}`);
        fail += 1;
    }
}

console.log('');
console.log(`${pass} passed, ${fail} failed`);
process.exit(fail ? 1 : 0);
