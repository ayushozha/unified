import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import test from "node:test";
import zlib from "node:zlib";
import { Wasmer } from "../dist/node.js";

// Not a WebC: the loader naming the image's first bytes proves it was given the
// image the CDN compressed, without needing a package.
const image = Buffer.from("image".repeat(8192));

/** Loads a package whose image a local CDN sends with `coding`; the load fails. */
async function loadFromCdn(context, coding) {
  const encoded = zlib.gzipSync(image);
  const requests = [];
  const cdn = createServer((request, response) => {
    requests.push(request.headers);
    response.writeHead(200, { "Content-Encoding": coding, "Content-Length": encoded.length }).end(encoded);
  });
  await new Promise(resolve => cdn.listen(0, "127.0.0.1", resolve));
  context.after(() => new Promise(resolve => { cdn.closeAllConnections(); cdn.close(resolve); }));
  const distribution = {
    webcManifest: JSON.stringify({ package: { wapm: { name: "sdk-test/encoded", version: "1.0.0" } } }),
    piritaDownloadUrl: `http://127.0.0.1:${cdn.address().port}/encoded.webc`,
    piritaSha256Hash: createHash("sha256").update(image).digest("hex"),
  };
  // The registry's address is fixed, so its answer is given here. The download
  // goes through the host's `fetch`.
  const hostFetch = globalThis.fetch;
  context.after(() => { globalThis.fetch = hostFetch; });
  globalThis.fetch = async (input, options) => {
    const url = input instanceof Request ? input.url : String(input);
    if (url !== "https://registry.wasmer.io/graphql") return hostFetch(input, options);
    return Response.json({ data: {
      getPackage: { packageName: "encoded", namespace: "sdk-test", versions: [{
        version: "1.0.0", isArchived: false, v2: distribution, v3: distribution,
      }] },
      info: { defaultFrontend: "https://wasmer.io/" },
    } });
  };
  const client = new Wasmer({ cache: false });
  try {
    const failure = await client.packages.load("sdk-test/encoded@1.0.0").then(() => undefined, error => error);
    return { failure, requests, url: distribution.piritaDownloadUrl };
  } finally { await client.close(); }
}

// `fetch` decodes the first coding and keeps the CDN's headers. It leaves a list with
// a coding it does not decode as sent, for the loader to decode.
for (const coding of ["gzip", "gzip, identity"]) {
  test(`a package download encoded as "${coding}" reaches the loader decoded once`, async context => {
    const { failure } = await loadFromCdn(context, coding);
    assert.equal(failure?.code, "PACKAGE_LOAD_FAILED");
    assert.match(failure.message, /but found "image"/);
  });
}

test("a package download asks for the codings the host's fetch asks for", async context => {
  const { requests, url } = await loadFromCdn(context, "gzip");
  await (await fetch(url)).arrayBuffer();
  const [download, plain] = requests;
  assert.equal(download.accept, "application/webc");
  assert.equal(download["accept-encoding"], plain["accept-encoding"]);
});
