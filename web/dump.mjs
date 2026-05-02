// Print a single module's stdout for visual comparison against `leighc run`.
import { readFile } from 'node:fs/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));

globalThis.fetch = async (url) => {
    const p = url.startsWith('file://')
        ? fileURLToPath(url)
        : join(here, url);
    const buf = await readFile(p);
    return {
        async arrayBuffer() { return buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength); },
        async json() { return JSON.parse(buf.toString('utf8')); },
    };
};

const { runLeighWasm } = await import(pathToFileURL(join(here, 'runtime.js')).href);

const name = process.argv[2] || 'display';
await runLeighWasm({
    wasmUrl: `${name}.wasm`,
    layoutsUrl: `${name}.layouts.json`,
    onLine: (l) => console.log(l),
});
