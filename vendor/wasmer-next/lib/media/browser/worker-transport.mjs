import { Status, WaitReasons, WAIT_FOREVER } from "../js/abi.gen.mjs";

const headerBytes = 16;
const responseMinimum = 128 * 1024;
const responseLimit = 128 * 1024 * 1024;
const requestDeadline = 5000;
const encoder = new TextEncoder();
const decoder = new TextDecoder();

function wake(state) {
  Atomics.add(state, 0, 1);
  Atomics.notify(state, 0);
}

function reply(buffer, result) {
  const control = new Int32Array(buffer, 0, headerBytes / 4);
  const payload = new Uint8Array(buffer, headerBytes);
  let offset = 0;
  const bytes = [];
  try {
    const json = encoder.encode(JSON.stringify(result, (_key, value) => {
      if (typeof value === "bigint") return { $int: value.toString() };
      if (value instanceof Uint8Array) {
        const view = { $bytes: [offset, value.byteLength] };
        offset += value.byteLength;
        bytes.push(value);
        return view;
      }
      return value;
    }));
    if (json.byteLength + offset > payload.byteLength) {
      Atomics.store(control, 2, Status.LimitExceeded);
    } else {
      payload.set(json);
      let cursor = json.byteLength;
      for (const part of bytes) {
        payload.set(part, cursor);
        cursor += part.byteLength;
      }
      Atomics.store(control, 1, json.byteLength);
    }
  } catch {
    Atomics.store(control, 2, Status.Error);
  }
  Atomics.store(control, 0, 1);
  Atomics.notify(control, 0, 1);
}

function readReply(buffer, control) {
  const status = Atomics.load(control, 2);
  if (status) return { status };
  const jsonLength = Atomics.load(control, 1);
  // TextDecoder requires an unshared copy of its input.
  const json = decoder.decode(new Uint8Array(buffer, headerBytes, jsonLength).slice());
  return JSON.parse(json, (_key, value) => {
    if (value && Object.hasOwn(value, "$int")) return BigInt(value.$int);
    if (value && Object.hasOwn(value, "$bytes")) {
      const [offset, size] = value.$bytes;
      return new Uint8Array(buffer, headerBytes + jsonLength + offset, size).slice();
    }
    return value;
  });
}

export function createMediaWorkerServer(makeHost) {
  const clients = new Set();
  let closed = false;
  const host = makeHost(() => {
    for (const { state } of clients) wake(state);
  });

  function remove(client) {
    if (!clients.delete(client)) return;
    Atomics.store(client.state, 1, 1);
    wake(client.state);
    client.port.close();
  }

  return {
    host,
    attach(port, signalBuffer) {
      if (closed) throw new Error("Media worker has closed");
      const state = new Int32Array(signalBuffer);
      if (state.length !== 2 || !(signalBuffer instanceof SharedArrayBuffer)) throw new TypeError("Invalid media wake signal");
      const client = { port, state };
      clients.add(client);
      port.onmessage = ({ data }) => {
        if (data?.close) {
          remove(client);
          return;
        }
        const { operation, args, buffer } = data ?? {};
        if (!(buffer instanceof SharedArrayBuffer) || buffer.byteLength < headerBytes ||
            buffer.byteLength > responseLimit || !Array.isArray(args)) return;
        let result;
        try {
          result = host.execute(operation, args);
        } catch {
          result = { status: Status.Error };
        }
        reply(buffer, result);
      };
      port.start();
    },
    close() {
      closed = true;
      for (const client of clients) remove(client);
      host.close();
    },
  };
}

/** How long a wait that can be interrupted sleeps before it asks again. */
const interruptSlice = 50;

export function createMediaWorkerClient(port, signalBuffer = new SharedArrayBuffer(8)) {
  const state = new Int32Array(signalBuffer);
  let buffer = new SharedArrayBuffer(responseMinimum);
  let closed = false;

  function close() {
    if (closed) return;
    closed = true;
    port.postMessage({ close: true });
    port.close();
    wake(state);
  }

  function call(operation, args, maximumReplyBytes = 0) {
    if (closed || Atomics.load(state, 1)) return { status: Status.Lost };
    if (!Number.isSafeInteger(maximumReplyBytes) || maximumReplyBytes < 0) return { status: Status.InvalidArgument };
    const needed = maximumReplyBytes + responseMinimum;
    if (needed > responseLimit) return { status: Status.LimitExceeded };
    if (needed > buffer.byteLength) buffer = new SharedArrayBuffer(needed);

    const control = new Int32Array(buffer, 0, headerBytes / 4);
    Atomics.store(control, 0, 0);
    Atomics.store(control, 1, 0);
    Atomics.store(control, 2, 0);
    port.postMessage({ operation, args, buffer });
    if (Atomics.wait(control, 0, 0, requestDeadline) === "timed-out") {
      close();
      return { status: Status.Lost };
    }
    return readReply(buffer, control);
  }

  return {
    signalBuffer,
    call,
    // `interrupted`, if given, says whether the guest's thread has a signal or is ending:
    // it is asked between waits of at most `interruptSlice` milliseconds, and the wait
    // then returns early, as Interrupted.
    wait(handle, timeout, interrupted) {
      const start = performance.now();
      const milliseconds = timeout === WAIT_FOREVER ? Infinity : Number(timeout) / 1e6;
      for (;;) {
        const current = Atomics.load(state, 0);
        const result = call("reasons", [handle]);
        if (result.status !== Status.Success || result.value) return result;
        // Sleep until woken, the deadline, or an interruption.
        for (;;) {
          const remaining = Math.max(0, milliseconds - (performance.now() - start));
          if (remaining === 0) return { status: Status.Success, value: 0 };
          if (interrupted?.()) return { status: Status.Success, value: WaitReasons.Interrupted };
          const slice = interrupted ? Math.min(remaining, interruptSlice) : remaining;
          if (Atomics.wait(state, 0, current, slice) !== "timed-out") break;
        }
        if (Atomics.load(state, 1)) return { status: Status.Success, value: WaitReasons.Interrupted };
      }
    },
    close,
  };
}
