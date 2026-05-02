use anyhow::Result;
use leighc::{LayoutKind, Layouts};
use std::sync::{Arc, Mutex};
use wasmtime::{Caller, Config, Engine, Extern, Linker, Module, Store};

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

const HEADER_SIZE: usize = 16;
const HEADER_HASH_OFFSET: usize = 0;
const HEADER_PARENT_OFFSET: usize = 8;
const HEADER_TYPE_ID_OFFSET: usize = 12;

const STRING_TYPE_ID: u32 = 0x8000_0001;

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = FNV_OFFSET;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

/// Compute a node's hash from its current memory state, write the result to its header.
/// Strings are recognized by their reserved type_id and hashed as raw bytes.
fn rehash_node(data: &mut [u8], node_ptr: usize, layouts: &Layouts) -> Option<u64> {
    if node_ptr + HEADER_SIZE > data.len() {
        return None;
    }
    let mut tid_bytes = [0u8; 4];
    tid_bytes.copy_from_slice(
        &data[node_ptr + HEADER_TYPE_ID_OFFSET..node_ptr + HEADER_TYPE_ID_OFFSET + 4],
    );
    let type_id = u32::from_le_bytes(tid_bytes);

    let layout = layouts.by_type_id.get(&type_id);

    let buf: Vec<u8> = if type_id == STRING_TYPE_ID {
        // Payload: [length:i32][bytes...]. Hash type_id || length || bytes.
        let payload_off = node_ptr + HEADER_SIZE;
        if payload_off + 4 > data.len() {
            return None;
        }
        let mut len_bytes = [0u8; 4];
        len_bytes.copy_from_slice(&data[payload_off..payload_off + 4]);
        let str_len = u32::from_le_bytes(len_bytes) as usize;
        let total = 4 + str_len;
        if payload_off + total > data.len() {
            return None;
        }
        let mut buf = Vec::with_capacity(4 + total);
        buf.extend_from_slice(&type_id.to_le_bytes());
        buf.extend_from_slice(&data[payload_off..payload_off + total]);
        buf
    } else if layout.map(|l| l.kind == LayoutKind::List).unwrap_or(false) {
        // Lists: payload is [length:i32][ptr:i32; length]. Hash:
        //   type_id || length || child_hash_0 || child_hash_1 || ...
        let payload_off = node_ptr + HEADER_SIZE;
        if payload_off + 4 > data.len() {
            return None;
        }
        let mut len_bytes = [0u8; 4];
        len_bytes.copy_from_slice(&data[payload_off..payload_off + 4]);
        let length = u32::from_le_bytes(len_bytes) as usize;
        let total = 4 + 4 * length;
        if payload_off + total > data.len() {
            return None;
        }
        let mut buf = Vec::with_capacity(4 + 4 + 8 * length);
        buf.extend_from_slice(&type_id.to_le_bytes());
        buf.extend_from_slice(&len_bytes);
        for i in 0..length {
            let ptr_off = payload_off + 4 + 4 * i;
            let mut p_bytes = [0u8; 4];
            p_bytes.copy_from_slice(&data[ptr_off..ptr_off + 4]);
            let child_ptr = u32::from_le_bytes(p_bytes) as usize;
            if child_ptr + 8 <= data.len() {
                buf.extend_from_slice(&data[child_ptr..child_ptr + 8]);
            } else {
                buf.extend_from_slice(&[0u8; 8]);
            }
        }
        buf
    } else {
        let payload_size = layout.map(|l| l.payload_size as usize).unwrap_or(0);
        let payload_off = node_ptr + HEADER_SIZE;
        if payload_off + payload_size > data.len() {
            return None;
        }
        let mut buf = Vec::with_capacity(4 + payload_size);
        buf.extend_from_slice(&type_id.to_le_bytes());

        let mut node_ptr_offsets: Vec<u32> = layout
            .map(|l| l.node_ptr_offsets.clone())
            .unwrap_or_default();
        node_ptr_offsets.sort();

        let mut i: usize = 0;
        let mut npo_iter = node_ptr_offsets.into_iter().peekable();
        while i < payload_size {
            if let Some(&next) = npo_iter.peek() {
                if next as usize == i {
                    let mut p_bytes = [0u8; 4];
                    p_bytes.copy_from_slice(&data[payload_off + i..payload_off + i + 4]);
                    let child_ptr = u32::from_le_bytes(p_bytes) as usize;
                    if child_ptr + 8 <= data.len() {
                        buf.extend_from_slice(&data[child_ptr..child_ptr + 8]);
                    } else {
                        buf.extend_from_slice(&[0u8; 8]);
                    }
                    i += 4;
                    npo_iter.next();
                    continue;
                }
            }
            buf.push(data[payload_off + i]);
            i += 1;
        }
        buf
    };

    let h = fnv1a_64(&buf);
    data[node_ptr + HEADER_HASH_OFFSET..node_ptr + HEADER_HASH_OFFSET + 8]
        .copy_from_slice(&h.to_le_bytes());
    Some(h)
}

fn read_parent(data: &[u8], node_ptr: usize) -> Option<usize> {
    if node_ptr + HEADER_PARENT_OFFSET + 4 > data.len() {
        return None;
    }
    let mut p_bytes = [0u8; 4];
    p_bytes.copy_from_slice(
        &data[node_ptr + HEADER_PARENT_OFFSET..node_ptr + HEADER_PARENT_OFFSET + 4],
    );
    Some(u32::from_le_bytes(p_bytes) as usize)
}

fn read_string(data: &[u8], ptr: usize) -> Option<String> {
    if ptr + HEADER_SIZE + 4 > data.len() {
        return None;
    }
    let mut tid = [0u8; 4];
    tid.copy_from_slice(&data[ptr + HEADER_TYPE_ID_OFFSET..ptr + HEADER_TYPE_ID_OFFSET + 4]);
    if u32::from_le_bytes(tid) != STRING_TYPE_ID {
        return None;
    }
    let payload_off = ptr + HEADER_SIZE;
    let mut len_bytes = [0u8; 4];
    len_bytes.copy_from_slice(&data[payload_off..payload_off + 4]);
    let n = u32::from_le_bytes(len_bytes) as usize;
    let bytes_off = payload_off + 4;
    if bytes_off + n > data.len() {
        return None;
    }
    Some(String::from_utf8_lossy(&data[bytes_off..bytes_off + n]).into_owned())
}

#[derive(Default, Clone)]
pub struct HostState {
    pub stdout: Arc<Mutex<Vec<String>>>,
    pub buffer: Arc<Mutex<String>>,
    pub layouts: Arc<Layouts>,
}

pub struct Runtime {
    engine: Engine,
}

impl Runtime {
    pub fn new() -> Self {
        let mut cfg = Config::new();
        cfg.wasm_multi_memory(false);
        let engine = Engine::new(&cfg).unwrap();
        Self { engine }
    }

    pub fn run(&self, wasm: &[u8], layouts: Layouts) -> Result<Vec<String>> {
        let module = Module::from_binary(&self.engine, wasm)?;
        let host = HostState {
            stdout: Default::default(),
            buffer: Default::default(),
            layouts: Arc::new(layouts),
        };
        let mut store = Store::new(&self.engine, host.clone());
        let mut linker: Linker<HostState> = Linker::new(&self.engine);

        // print: append integer's decimal form to the line buffer.
        linker.func_wrap(
            "env",
            "print",
            |caller: Caller<'_, HostState>, value: i64| {
                caller
                    .data()
                    .buffer
                    .lock()
                    .unwrap()
                    .push_str(&value.to_string());
            },
        )?;

        // __leigh_print_str(ptr): read the string blob and append its bytes to the buffer.
        linker.func_wrap(
            "env",
            "__leigh_print_str",
            |mut caller: Caller<'_, HostState>, ptr: i32| {
                let mem = match caller.get_export("memory") {
                    Some(Extern::Memory(m)) => m,
                    _ => return,
                };
                let data = mem.data(&caller);
                if let Some(s) = read_string(data, ptr as usize) {
                    caller.data().buffer.lock().unwrap().push_str(&s);
                }
            },
        )?;

        // __leigh_flush(): emit the buffered content as one stdout line; clear buffer.
        linker.func_wrap(
            "env",
            "__leigh_flush",
            |caller: Caller<'_, HostState>| {
                let mut buf = caller.data().buffer.lock().unwrap();
                let line = std::mem::take(&mut *buf);
                caller.data().stdout.lock().unwrap().push(line);
            },
        )?;

        linker.func_wrap(
            "env",
            "__leigh_hash",
            |mut caller: Caller<'_, HostState>,
             node_ptr: i32,
             _type_id: i32,
             _payload_size: i32| {
                let mem = match caller.get_export("memory") {
                    Some(Extern::Memory(m)) => m,
                    _ => return,
                };
                let layouts = caller.data().layouts.clone();
                let data = mem.data_mut(&mut caller);
                rehash_node(data, node_ptr as usize, &layouts);
            },
        )?;

        linker.func_wrap(
            "env",
            "__leigh_rehash_chain",
            |mut caller: Caller<'_, HostState>, node_ptr: i32| {
                let mem = match caller.get_export("memory") {
                    Some(Extern::Memory(m)) => m,
                    _ => return,
                };
                let layouts = caller.data().layouts.clone();
                let data = mem.data_mut(&mut caller);

                let mut cur = node_ptr as usize;
                let mut seen = 0usize;
                while cur != 0 && seen < 4096 {
                    if rehash_node(data, cur, &layouts).is_none() {
                        break;
                    }
                    let parent = match read_parent(data, cur) {
                        Some(p) => p,
                        None => break,
                    };
                    cur = parent;
                    seen += 1;
                }
            },
        )?;

        let instance = linker.instantiate(&mut store, &module)?;
        if let Some(main) = instance.get_func(&mut store, "main") {
            let ty = main.ty(&store);
            let n_results = ty.results().len();
            let mut results = vec![wasmtime::Val::I64(0); n_results];
            main.call(&mut store, &[], &mut results)?;
        }

        let lines = host.stdout.lock().unwrap().clone();
        Ok(lines)
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}
