import { Status as status } from "../js/abi.gen.mjs";

function key(token) {
  if (token?.id?.length !== 2 || token.id.some(value => typeof value !== "bigint")) return null;
  if (token.id.every(value => value === 0n)) return null;
  return token.id.map(value => BigInt.asUintN(64, value).toString(16)).join(":");
}

function newToken(existing) {
  for (;;) {
    const parts = crypto.getRandomValues(new BigUint64Array(2));
    const token = Object.freeze({ id: Object.freeze(Array.from(parts)) });
    const id = key(token);
    if (id && !existing.has(id)) return token;
  }
}

function fail(status) {
  throw Object.assign(new Error("External media image operation failed"), { status });
}

// Create one registry per embedder scope and give both providers the same registry.
export function createExternalImages({ maxImages = 32, maxPinned = 3, maxCopies = 16 } = {}) {
  if (![maxImages, maxPinned, maxCopies].every(value => Number.isSafeInteger(value) && value > 0)) {
    fail(status.InvalidArgument);
  }
  const targets = new Map();
  const devices = new Map();
  const images = new Map();
  const frames = new Map();
  let pinned = 0;
  let copies = 0;
  let closed = false;

  function release(image) {
    if (image.live || image.pending) return;
    image.frame.close();
  }

  function unexport(image) {
    if (!image.live) return;
    image.live = false;
    images.delete(key(image.token));
    image.target.images.delete(image);
    if (image.exports) {
      image.exports.delete(image.target);
      if (!image.exports.size) frames.delete(image.source);
    }
    release(image);
  }

  function invalidate(target) {
    targets.delete(key(target.token));
    if (devices.get(target.device) === target) devices.delete(target.device);
    for (const image of target.images) unexport(image);
  }

  return {
    registerDevice(device) {
      if (closed) fail(status.Lost);
      if (typeof device?.queue?.copyExternalImageToTexture !== "function") fail(status.Unsupported);
      if (devices.has(device)) return devices.get(device).token;
      const token = newToken(targets);
      const target = { token, device, images: new Set() };
      targets.set(key(token), target);
      devices.set(device, target);
      void device.lost?.then(() => invalidate(target));
      return token;
    },
    unregisterDevice(device) {
      const target = devices.get(device);
      if (target) invalidate(target);
    },
    export(token, frame) {
      const target = targets.get(key(token));
      if (!target) fail(status.InvalidHandle);
      let exports = frames.get(frame);
      const previous = exports?.get(target);
      if (previous) return previous.token;
      if (images.size >= maxImages || pinned >= maxPinned) fail(status.LimitExceeded);
      const imageToken = newToken(images);
      const cloned = frame.clone();
      if (!exports) {
        exports = new Map();
        frames.set(frame, exports);
      }
      const image = { token: imageToken, frame: cloned, source: frame, target, exports, live: true, pending: 0 };
      images.set(key(imageToken), image);
      exports.set(target, image);
      target.images.add(image);
      return imageToken;
    },
    receive(token, imageToken, transferredFrame) {
      const target = targets.get(key(token));
      const id = key(imageToken);
      if (!target) fail(status.InvalidHandle);
      if (!id || images.has(id)) fail(status.InvalidArgument);
      if (images.size >= maxImages || pinned >= maxPinned) fail(status.LimitExceeded);
      const image = { token: imageToken, frame: transferredFrame, target, live: true, pending: 0 };
      images.set(id, image);
      target.images.add(image);
      return () => unexport(image);
    },
    closeFrame(frame) {
      const exports = frames.get(frame);
      if (exports) for (const image of exports.values()) unexport(image);
    },
    async copy(queue, imageToken, source, destination, size) {
      const image = images.get(key(imageToken));
      if (!image || image.target.device.queue !== queue) return status.InvalidHandle;
      if (copies >= maxCopies || (!image.pending && pinned >= maxPinned)) return status.LimitExceeded;
      const device = image.target.device;
      copies++;
      if (!image.pending++) pinned++;
      try {
        device.pushErrorScope("validation");
        let thrown;
        try {
          queue.copyExternalImageToTexture({ ...source, source: image.frame }, destination, size);
        } catch (error) {
          thrown = error;
        }
        const error = device.popErrorScope();
        const completed = queue.onSubmittedWorkDone();
        const [validation, completion] = await Promise.allSettled([error, completed]);
        if (validation.status === "rejected" || completion.status === "rejected") return status.Lost;
        return thrown || validation.value ? status.InvalidArgument : status.Success;
      } catch {
        return status.Error;
      } finally {
        copies--;
        if (!--image.pending) pinned--;
        release(image);
      }
    },
    close() {
      closed = true;
      for (const target of targets.values()) invalidate(target);
    },
  };
}

// Attach the receiving half to a dedicated media-worker port in the GPU owner.
export function acceptRemoteImages(registry, port) {
  const owned = new Map();
  function close() {
    for (const release of owned.values()) release();
    owned.clear();
    port.close();
  }
  port.onmessage = ({ data }) => {
    if (data?.type === "close") {
      close();
      return;
    }
    if (data?.type === "release") {
      const id = key(data.image);
      owned.get(id)?.();
      owned.delete(id);
      return;
    }
    if (data?.type !== "export" || !(data.reply instanceof SharedArrayBuffer) || data.reply.byteLength !== 4) {
      data?.frame?.close?.();
      return;
    }
    const response = new Int32Array(data.reply);
    let result = status.Success;
    try {
      const id = key(data.image);
      if (!(data.frame instanceof VideoFrame) || !id || owned.has(id)) fail(status.InvalidArgument);
      owned.set(id, registry.receive(data.target, data.image, data.frame));
    } catch (error) {
      data.frame?.close?.();
      result = error.status ?? status.Error;
    }
    Atomics.store(response, 0, result);
    Atomics.notify(response, 0);
  };
  port.start();
  return { close };
}

// Media host worker only. A returned token has already been published to the GPU owner.
export function createRemoteImages(port, { maxImages = 32, timeoutMs = 1000 } = {}) {
  const frameExports = new Map();
  const tokens = new Set();
  let closed = false;
  function close() {
    if (closed) return;
    closed = true;
    frameExports.clear();
    tokens.clear();
    port.postMessage({ type: "close" });
    port.close();
  }
  return {
    export(target, frame) {
      if (closed) fail(status.Lost);
      const targetID = key(target);
      if (!targetID) fail(status.InvalidArgument);
      let exports = frameExports.get(frame);
      const existing = exports?.get(targetID);
      if (existing) return existing;
      if (tokens.size >= maxImages) fail(status.LimitExceeded);

      const image = newToken(tokens);
      const reply = new SharedArrayBuffer(4);
      const cloned = frame.clone();
      try {
        port.postMessage({ type: "export", target, image, reply, frame: cloned }, [cloned]);
      } catch (error) {
        cloned.close();
        throw error;
      }
      const response = new Int32Array(reply);
      if (Atomics.wait(response, 0, 0, timeoutMs) === "timed-out") {
        close();
        fail(status.Lost);
      }
      const result = Atomics.load(response, 0);
      if (result !== status.Success) fail(result);
      if (!exports) {
        exports = new Map();
        frameExports.set(frame, exports);
      }
      exports.set(targetID, image);
      tokens.add(key(image));
      return image;
    },
    closeFrame(frame) {
      const exports = frameExports.get(frame);
      if (!exports) return;
      for (const image of exports.values()) {
        tokens.delete(key(image));
        port.postMessage({ type: "release", image });
      }
      frameExports.delete(frame);
    },
    close,
  };
}
