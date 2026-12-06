/* @ts-self-types="./pack_bridge.d.ts" */

export class Bridge {
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        BridgeFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_bridge_free(ptr, 0);
    }
    /**
     * Rarity of each atlas slot (slot = roll order or the caller's index).
     * @returns {Uint32Array}
     */
    card_rarities() {
        const ret = wasm.bridge_card_rarities(this.__wbg_ptr);
        var v1 = getArrayU32FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
        return v1;
    }
    /**
     * @returns {number}
     */
    cards_len() {
        const ret = wasm.bridge_cards_len(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * CardInstance array (20 f32 each, `cards_len` used; the buffer never moves).
     * @returns {number}
     */
    cards_ptr() {
        const ret = wasm.bridge_cards_ptr(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * [free nodes, length ratio, worst stretch (units), worst node, nan 0|1,
     *  speed avg (units/s), speed max (units/s), max-speed node, sim steps last frame]
     * @returns {Float32Array}
     */
    debug_stats() {
        const ret = wasm.bridge_debug_stats(this.__wbg_ptr);
        var v1 = getArrayF32FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
        return v1;
    }
    /**
     * The sequence is over (Done and the fan has settled).
     * @returns {boolean}
     */
    finished() {
        const ret = wasm.bridge_finished(this.__wbg_ptr);
        return ret !== 0;
    }
    /**
     * Length in elements (f32 or u32). Unknown ids are an error.
     * @param {number} mesh
     * @param {number} attr
     * @returns {number}
     */
    mesh_len(mesh, attr) {
        const ret = wasm.bridge_mesh_len(this.__wbg_ptr, mesh, attr);
        if (ret[2]) {
            throw takeFromExternrefTable0(ret[1]);
        }
        return ret[0] >>> 0;
    }
    /**
     * attr: 0 positions, 1 normals, 2 uvs, 3 attrs, 4 indices. Unknown ids are an error.
     * @param {number} mesh
     * @param {number} attr
     * @returns {number}
     */
    mesh_ptr(mesh, attr) {
        const ret = wasm.bridge_mesh_ptr(this.__wbg_ptr, mesh, attr);
        if (ret[2]) {
            throw takeFromExternrefTable0(ret[1]);
        }
        return ret[0] >>> 0;
    }
    /**
     * @param {number} seed
     */
    constructor(seed) {
        const ret = wasm.bridge_new(seed);
        this.__wbg_ptr = ret;
        BridgeFinalization.register(this, this.__wbg_ptr, this);
        return this;
    }
    /**
     * @returns {number}
     */
    node_t_ptr() {
        const ret = wasm.bridge_node_t_ptr(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Pack constants the shaders need (width, height, crimp, teeth, tooth depth, strip width).
     * @returns {Float32Array}
     */
    pack_dims() {
        const ret = wasm.bridge_pack_dims(this.__wbg_ptr);
        var v1 = getArrayF32FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
        return v1;
    }
    /**
     * The cup's model matrix (pack pose plus the reveal drop): `uniforms.pack_model`.
     * @returns {number}
     */
    pack_model_ptr() {
        const ret = wasm.bridge_pack_model_ptr(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * @returns {number}
     */
    phase() {
        const ret = wasm.bridge_phase(this.__wbg_ptr);
        return ret;
    }
    /**
     * @returns {number}
     */
    progress() {
        const ret = wasm.bridge_progress(this.__wbg_ptr);
        return ret;
    }
    /**
     * Fresh pack; every buffer is rewritten in place.
     * @param {number} seed
     */
    reset(seed) {
        wasm.bridge_reset(this.__wbg_ptr, seed);
    }
    /**
     * @returns {number}
     */
    rigidity() {
        const ret = wasm.bridge_rigidity(this.__wbg_ptr);
        return ret;
    }
    /**
     * Cards supplied by the page: one rarity (0–3) per card in the caller's order; empty = rolled
     * from the seed. At most 14. Resets the pack.
     * @param {Uint32Array | number[]} rarities
     */
    set_cards(rarities) {
        const ptr0 = passArray32ToWasm0(rarities, wasm.__wbindgen_malloc);
        const len0 = WASM_VECTOR_LEN;
        wasm.bridge_set_cards(this.__wbg_ptr, ptr0, len0);
    }
    /**
     * Fanfare pacing for the pack style: auto-peel turns/s, reveal s, slide s, final slide s
     * (the one that uncovers the last card), fan s, glow multiplier, burst s. Values are clamped in the core.
     * @param {number} peel_turns_per_sec
     * @param {number} reveal
     * @param {number} slide
     * @param {number} final_slide
     * @param {number} fan
     * @param {number} flash
     * @param {number} burst
     */
    set_pacing(peel_turns_per_sec, reveal, slide, final_slide, fan, flash, burst) {
        wasm.bridge_set_pacing(this.__wbg_ptr, peel_turns_per_sec, reveal, slide, final_slide, fan, flash, burst);
    }
    /**
     * @param {number} k
     */
    set_rigidity(k) {
        wasm.bridge_set_rigidity(this.__wbg_ptr, k);
    }
    /**
     * Debug comparison: true reproduces the spike's tear-front behaviour.
     * @param {boolean} on
     */
    set_spike_behaviour(on) {
        wasm.bridge_set_spike_behaviour(this.__wbg_ptr, on);
    }
    /**
     * 0 spin, 1 drag (drag arrives with Task 7; it currently holds the pack still).
     * @param {number} m
     */
    set_twist_mode(m) {
        wasm.bridge_set_twist_mode(this.__wbg_ptr, m);
    }
    /**
     * @param {number} w
     * @param {number} h
     */
    set_viewport(w, h) {
        wasm.bridge_set_viewport(this.__wbg_ptr, w, h);
    }
    /**
     * @returns {number}
     */
    sim_time() {
        const ret = wasm.bridge_sim_time(this.__wbg_ptr);
        return ret;
    }
    /**
     * @returns {boolean}
     */
    sliding() {
        const ret = wasm.bridge_sliding(this.__wbg_ptr);
        return ret !== 0;
    }
    /**
     * @returns {number}
     */
    spin() {
        const ret = wasm.bridge_spin(this.__wbg_ptr);
        return ret;
    }
    /**
     * @returns {number}
     */
    spin_max() {
        const ret = wasm.bridge_spin_max(this.__wbg_ptr);
        return ret;
    }
    /**
     * One frame: `dt` seconds (clamped in the core), pointer in NDC, flags (1 next, 2 auto-peel).
     * @param {number} dt
     * @param {number} px
     * @param {number} py
     * @param {boolean} down
     * @param {number} flags
     */
    step(dt, px, py, down, flags) {
        wasm.bridge_step(this.__wbg_ptr, dt, px, py, down, flags);
    }
    /**
     * @returns {number}
     */
    strip_opacity() {
        const ret = wasm.bridge_strip_opacity(this.__wbg_ptr);
        return ret;
    }
    /**
     * Drag mode helper: [dir x, dir y] (unit, NDC, +y up) the strip runs on screen at the tear
     * front, and the projected length of one turn there (NDC). Useful for hints and tests.
     * @returns {Float32Array}
     */
    tear_tangent() {
        const ret = wasm.bridge_tear_tangent(this.__wbg_ptr);
        var v1 = getArrayF32FromWasm0(ret[0], ret[1]).slice();
        wasm.__wbindgen_free(ret[0], ret[1] * 4, 4);
        return v1;
    }
    /**
     * @returns {number}
     */
    top_card() {
        const ret = wasm.bridge_top_card(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * @returns {number}
     */
    total_turns() {
        const ret = wasm.bridge_total_turns(this.__wbg_ptr);
        return ret;
    }
    /**
     * @returns {number}
     */
    twist_mode() {
        const ret = wasm.bridge_twist_mode(this.__wbg_ptr);
        return ret;
    }
    /**
     * FrameUniforms, 192 bytes (48 f32).
     * @returns {number}
     */
    uniforms_ptr() {
        const ret = wasm.bridge_uniforms_ptr(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * @returns {number}
     */
    wrapper_across() {
        const ret = wasm.bridge_wrapper_across(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * True once after any change to the wrapper buffers; clears the flag.
     * @returns {boolean}
     */
    wrapper_dirty() {
        const ret = wasm.bridge_wrapper_dirty(this.__wbg_ptr);
        return ret !== 0;
    }
    /**
     * @returns {number}
     */
    wrapper_nodes() {
        const ret = wasm.bridge_wrapper_nodes(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * @returns {number}
     */
    yaw() {
        const ret = wasm.bridge_yaw(this.__wbg_ptr);
        return ret;
    }
}
if (Symbol.dispose) Bridge.prototype[Symbol.dispose] = Bridge.prototype.free;
function __wbg_get_imports() {
    const import0 = {
        __proto__: null,
        __wbg_Error_208446807d0d1e30: function(arg0, arg1) {
            const ret = Error(getStringFromWasm0(arg0, arg1));
            return ret;
        },
        __wbg___wbindgen_throw_4c88d8bf264fd984: function(arg0, arg1) {
            throw new Error(getStringFromWasm0(arg0, arg1));
        },
        __wbg_error_757e9472f8410341: function(arg0, arg1) {
            let deferred0_0;
            let deferred0_1;
            try {
                deferred0_0 = arg0;
                deferred0_1 = arg1;
                console.error(getStringFromWasm0(arg0, arg1));
            } finally {
                wasm.__wbindgen_free(deferred0_0, deferred0_1, 1);
            }
        },
        __wbg_new_bb74001155cb8ca8: function() {
            const ret = new Error();
            return ret;
        },
        __wbg_stack_575c4e0918581b9c: function(arg0, arg1) {
            const ret = arg1.stack;
            const ptr1 = passStringToWasm0(ret, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
            const len1 = WASM_VECTOR_LEN;
            getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 1, len1, true);
            getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 0, ptr1, true);
        },
        __wbindgen_init_externref_table: function() {
            const table = wasm.__wbindgen_externrefs;
            table.set(0, undefined);
            table.set(1024, undefined);
            table.set(1025, null);
            table.set(1026, true);
            table.set(1027, false);
        },
    };
    return {
        __proto__: null,
        "./pack_bridge_bg.js": import0,
    };
}

const BridgeFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_bridge_free(ptr, 1));

function getArrayF32FromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return getFloat32ArrayMemory0().subarray(ptr / 4, ptr / 4 + len);
}

function getArrayU32FromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return getUint32ArrayMemory0().subarray(ptr / 4, ptr / 4 + len);
}

let cachedDataViewMemory0 = null;
function getDataViewMemory0() {
    if (cachedDataViewMemory0 === null || cachedDataViewMemory0.buffer.detached === true || (cachedDataViewMemory0.buffer.detached === undefined && cachedDataViewMemory0.buffer !== wasm.memory.buffer)) {
        cachedDataViewMemory0 = new DataView(wasm.memory.buffer);
    }
    return cachedDataViewMemory0;
}

let cachedFloat32ArrayMemory0 = null;
function getFloat32ArrayMemory0() {
    if (cachedFloat32ArrayMemory0 === null || cachedFloat32ArrayMemory0.byteLength === 0) {
        cachedFloat32ArrayMemory0 = new Float32Array(wasm.memory.buffer);
    }
    return cachedFloat32ArrayMemory0;
}

function getStringFromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return decodeText(getUint8ArrayMemory0().subarray(ptr, ptr + len));
}

let cachedUint32ArrayMemory0 = null;
function getUint32ArrayMemory0() {
    if (cachedUint32ArrayMemory0 === null || cachedUint32ArrayMemory0.byteLength === 0) {
        cachedUint32ArrayMemory0 = new Uint32Array(wasm.memory.buffer);
    }
    return cachedUint32ArrayMemory0;
}

let cachedUint8ArrayMemory0 = null;
function getUint8ArrayMemory0() {
    if (cachedUint8ArrayMemory0 === null || cachedUint8ArrayMemory0.byteLength === 0) {
        cachedUint8ArrayMemory0 = new Uint8Array(wasm.memory.buffer);
    }
    return cachedUint8ArrayMemory0;
}

function passArray32ToWasm0(arg, malloc) {
    const ptr = malloc(arg.length * 4, 4) >>> 0;
    getUint32ArrayMemory0().set(arg, ptr / 4);
    WASM_VECTOR_LEN = arg.length;
    return ptr;
}

function passStringToWasm0(arg, malloc, realloc) {
    if (realloc === undefined) {
        const buf = cachedTextEncoder.encode(arg);
        const ptr = malloc(buf.length, 1) >>> 0;
        getUint8ArrayMemory0().subarray(ptr, ptr + buf.length).set(buf);
        WASM_VECTOR_LEN = buf.length;
        return ptr;
    }

    let len = arg.length;
    let ptr = malloc(len, 1) >>> 0;

    const mem = getUint8ArrayMemory0();

    let offset = 0;

    for (; offset < len; offset++) {
        const code = arg.charCodeAt(offset);
        if (code > 0x7F) break;
        mem[ptr + offset] = code;
    }
    if (offset !== len) {
        if (offset !== 0) {
            arg = arg.slice(offset);
        }
        ptr = realloc(ptr, len, len = offset + arg.length * 3, 1) >>> 0;
        const view = getUint8ArrayMemory0().subarray(ptr + offset, ptr + len);
        const ret = cachedTextEncoder.encodeInto(arg, view);

        offset += ret.written;
        ptr = realloc(ptr, len, offset, 1) >>> 0;
    }

    WASM_VECTOR_LEN = offset;
    return ptr;
}

function takeFromExternrefTable0(idx) {
    const value = wasm.__wbindgen_externrefs.get(idx);
    wasm.__externref_table_dealloc(idx);
    return value;
}

let cachedTextDecoder = new TextDecoder('utf-8', { ignoreBOM: true });
cachedTextDecoder.decode();
const MAX_SAFARI_DECODE_BYTES = 2146435072;
let numBytesDecoded = 0;
function decodeText(bytes) {
    numBytesDecoded += bytes.length;
    if (numBytesDecoded >= MAX_SAFARI_DECODE_BYTES) {
        cachedTextDecoder = new TextDecoder('utf-8', { ignoreBOM: true });
        cachedTextDecoder.decode();
        numBytesDecoded = bytes.length;
    }
    return cachedTextDecoder.decode(bytes);
}

const cachedTextEncoder = new TextEncoder();

if (!('encodeInto' in cachedTextEncoder)) {
    cachedTextEncoder.encodeInto = function (arg, view) {
        const buf = cachedTextEncoder.encode(arg);
        view.set(buf);
        return {
            read: arg.length,
            written: buf.length
        };
    };
}

let WASM_VECTOR_LEN = 0;

let wasmModule, wasmInstance, wasm;
function __wbg_finalize_init(instance, module) {
    wasmInstance = instance;
    wasm = instance.exports;
    wasmModule = module;
    cachedDataViewMemory0 = null;
    cachedFloat32ArrayMemory0 = null;
    cachedUint32ArrayMemory0 = null;
    cachedUint8ArrayMemory0 = null;
    wasm.__wbindgen_start();
    return wasm;
}

async function __wbg_load(module, imports) {
    if (typeof Response === 'function' && module instanceof Response) {
        if (!module.ok) {
            throw new Error(`failed to fetch Wasm: ${module.status} ${module.statusText} fetching '${module.url}'`);
        }

        if (typeof WebAssembly.instantiateStreaming === 'function') {
            try {
                return await WebAssembly.instantiateStreaming(module, imports);
            } catch (e) {
                const validResponse = expectedResponseType(module.type);

                if (validResponse && module.headers.get('Content-Type') !== 'application/wasm') {
                    console.warn("`WebAssembly.instantiateStreaming` failed because your server does not serve Wasm with `application/wasm` MIME type. Falling back to `WebAssembly.instantiate` which is slower. Original error:\n", e);

                } else { throw e; }
            }
        }

        const bytes = await module.arrayBuffer();
        return await WebAssembly.instantiate(bytes, imports);
    } else {
        const instance = await WebAssembly.instantiate(module, imports);

        if (instance instanceof WebAssembly.Instance) {
            return { instance, module };
        } else {
            return instance;
        }
    }

    function expectedResponseType(type) {
        switch (type) {
            case 'basic': case 'cors': case 'default': return true;
        }
        return false;
    }
}

function initSync(module) {
    if (wasm !== undefined) return wasm;


    if (module !== undefined) {
        if (Object.getPrototypeOf(module) === Object.prototype) {
            ({module} = module)
        } else {
            console.warn('using deprecated parameters for `initSync()`; pass a single object instead')
        }
    }

    const imports = __wbg_get_imports();
    if (!(module instanceof WebAssembly.Module)) {
        module = new WebAssembly.Module(module);
    }
    const instance = new WebAssembly.Instance(module, imports);
    return __wbg_finalize_init(instance, module);
}

let __wbg_init_promise;
async function __wbg_init(module_or_path) {
    if (wasm !== undefined) return wasm;
    if (__wbg_init_promise === undefined) {
        __wbg_init_promise = __wbg_init_once(module_or_path);
        __wbg_init_promise.catch(() => { __wbg_init_promise = undefined; });
    }
    return __wbg_init_promise;
}

async function __wbg_init_once(module_or_path) {

    if (module_or_path !== undefined) {
        if (Object.getPrototypeOf(module_or_path) === Object.prototype) {
            ({module_or_path} = module_or_path)
        } else {
            console.warn('using deprecated parameters for the initialization function; pass a single object instead')
        }
    }

    if (module_or_path === undefined) {
        module_or_path = new URL('pack_bridge_bg.wasm', import.meta.url);
    }
    const imports = __wbg_get_imports();

    if (typeof module_or_path === 'string' || (typeof Request === 'function' && module_or_path instanceof Request) || (typeof URL === 'function' && module_or_path instanceof URL)) {
        module_or_path = fetch(module_or_path);
    }

    const { instance, module } = await __wbg_load(await module_or_path, imports);

    return __wbg_finalize_init(instance, module);
}

export { initSync, __wbg_init as default };
