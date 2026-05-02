// JS port of the Leigh runtime. Mirrors leigh-runtime/src/lib.rs exactly so
// hashes match between native + browser. Any change to the hashing or layout
// has to be made in BOTH places — see CLAUDE.md.

const FNV_OFFSET = 0xcbf29ce484222325n;
const FNV_PRIME = 0x100000001b3n;
const STRING_TYPE_ID = 0x80000001;

const HEADER_SIZE = 16;
const HEADER_HASH_OFFSET = 0;
const HEADER_PARENT_OFFSET = 8;
const HEADER_TYPE_ID_OFFSET = 12;

function fnv1a64(bytes) {
    let h = FNV_OFFSET;
    const mask = (1n << 64n) - 1n;
    for (const b of bytes) {
        h ^= BigInt(b);
        h = (h * FNV_PRIME) & mask;
    }
    return h;
}

function readU32(view, offset) {
    return view.getUint32(offset, true);
}
function writeU64(view, offset, value) {
    view.setBigUint64(offset, value, true);
}

function rehashNode(memory, nodePtr, layouts) {
    const view = new DataView(memory.buffer);
    const bytes = new Uint8Array(memory.buffer);
    if (nodePtr + HEADER_SIZE > bytes.length) return null;

    const typeId = readU32(view, nodePtr + HEADER_TYPE_ID_OFFSET);
    const layout = layouts.by_type_id[String(typeId)];
    let buf;

    if (typeId === STRING_TYPE_ID) {
        const payloadOff = nodePtr + HEADER_SIZE;
        if (payloadOff + 4 > bytes.length) return null;
        const strLen = readU32(view, payloadOff);
        const total = 4 + strLen;
        if (payloadOff + total > bytes.length) return null;
        buf = new Uint8Array(4 + total);
        new DataView(buf.buffer).setUint32(0, typeId, true);
        buf.set(bytes.subarray(payloadOff, payloadOff + total), 4);
    } else if (layout && layout.kind === 'List') {
        // Lists: payload = [length:i32][ptr:i32; length].
        // Hash = type_id || length || child_hash[0..length]
        const payloadOff = nodePtr + HEADER_SIZE;
        if (payloadOff + 4 > bytes.length) return null;
        const length = readU32(view, payloadOff);
        const total = 4 + 4 * length;
        if (payloadOff + total > bytes.length) return null;
        const out = [];
        const tidBuf = new Uint8Array(4);
        new DataView(tidBuf.buffer).setUint32(0, typeId, true);
        out.push(...tidBuf);
        out.push(...bytes.subarray(payloadOff, payloadOff + 4)); // length
        for (let i = 0; i < length; i++) {
            const ptrOff = payloadOff + 4 + 4 * i;
            const childPtr = readU32(view, ptrOff);
            if (childPtr + 8 <= bytes.length) {
                out.push(...bytes.subarray(childPtr, childPtr + 8));
            } else {
                out.push(0, 0, 0, 0, 0, 0, 0, 0);
            }
        }
        buf = new Uint8Array(out);
    } else {
        const payloadSize = layout ? layout.payload_size : 0;
        const payloadOff = nodePtr + HEADER_SIZE;
        if (payloadOff + payloadSize > bytes.length) return null;

        const nodePtrOffsets = layout ? [...layout.node_ptr_offsets].sort((a, b) => a - b) : [];
        const out = [];
        // type_id LE
        const tidBuf = new Uint8Array(4);
        new DataView(tidBuf.buffer).setUint32(0, typeId, true);
        out.push(...tidBuf);

        let i = 0;
        let npoIdx = 0;
        while (i < payloadSize) {
            if (npoIdx < nodePtrOffsets.length && nodePtrOffsets[npoIdx] === i) {
                const childPtr = readU32(view, payloadOff + i);
                if (childPtr + 8 <= bytes.length) {
                    out.push(...bytes.subarray(childPtr, childPtr + 8));
                } else {
                    out.push(0, 0, 0, 0, 0, 0, 0, 0);
                }
                i += 4;
                npoIdx += 1;
            } else {
                out.push(bytes[payloadOff + i]);
                i += 1;
            }
        }
        buf = new Uint8Array(out);
    }

    const h = fnv1a64(buf);
    writeU64(view, nodePtr + HEADER_HASH_OFFSET, h);
    return h;
}

function readParent(view, nodePtr) {
    return readU32(view, nodePtr + HEADER_PARENT_OFFSET);
}

function readString(memory, ptr) {
    const view = new DataView(memory.buffer);
    const bytes = new Uint8Array(memory.buffer);
    if (ptr + HEADER_SIZE + 4 > bytes.length) return null;
    const tid = readU32(view, ptr + HEADER_TYPE_ID_OFFSET);
    if (tid !== STRING_TYPE_ID) return null;
    const payloadOff = ptr + HEADER_SIZE;
    const n = readU32(view, payloadOff);
    const bytesOff = payloadOff + 4;
    if (bytesOff + n > bytes.length) return null;
    return new TextDecoder().decode(bytes.subarray(bytesOff, bytesOff + n));
}

export async function runLeighWasm({ wasmUrl, layoutsUrl, onLine }) {
    const [wasmRes, layoutsRes] = await Promise.all([
        fetch(wasmUrl),
        fetch(layoutsUrl),
    ]);
    const wasmBytes = await wasmRes.arrayBuffer();
    const layouts = await layoutsRes.json();

    const state = {
        buffer: '',
    };

    let memory = null;

    const imports = {
        env: {
            print: (value) => {
                state.buffer += value.toString();
            },
            __leigh_print_str: (ptr) => {
                const s = readString(memory, ptr);
                if (s !== null) state.buffer += s;
            },
            __leigh_flush: () => {
                onLine(state.buffer);
                state.buffer = '';
            },
            __leigh_hash: (nodePtr, _typeId, _payloadSize) => {
                rehashNode(memory, nodePtr, layouts);
            },
            __leigh_rehash_chain: (nodePtr) => {
                const view = new DataView(memory.buffer);
                let cur = nodePtr;
                let seen = 0;
                while (cur !== 0 && seen < 4096) {
                    if (rehashNode(memory, cur, layouts) === null) break;
                    cur = readParent(view, cur);
                    seen += 1;
                }
            },
        },
    };

    const { instance } = await WebAssembly.instantiate(wasmBytes, imports);
    memory = instance.exports.memory;

    if (typeof instance.exports.main === 'function') {
        instance.exports.main();
    }

    return { instance, memory };
}
