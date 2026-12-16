// The worker of runtime_hooks.js: loads the fixture and runs its tests.

const failed = (name, error) => [{ name, failure: String(error?.stack ?? error), milliseconds: 0 }];

const proxy = new URL(location.href).searchParams.has('proxy');
const hooks = {};
if (proxy) globalThis.__bibWASIXHost = { sdkHostServices: () => hooks };

let fixture = null;
try {
  const loaded = await import('./out/runtime_hooks/runtime_hooks.js');
  await loaded.default();
  fixture = loaded;
} catch (error) {
  postMessage(failed('loading the fixture (tests/browser/build-runtime-hooks.sh builds it)', error));
}
if (fixture !== null && proxy) {
  // A real Worker bootstrap removes its private registry before starting
  // the guest. A lookalike installed by the guest must not take its place.
  delete globalThis.__bibWASIXHost;
  const name = 'a worker proxy presents synchronously under JavaScript with the right canvas scope';
  const started = performance.now();
  const calls = [];
  globalThis.__wasmerWebGpuHostCreated = () => { throw new Error('guest hook called'); };
  hooks.__wasmerWebGpuHostCreated = (_host, scope) => calls.push('created ' + scope);
  hooks.__wasmerWebGpuSharedHost = ({ canvasScope }) => ({
    synchronousImports: true,
    setMemory: (memory) => calls.push('bound ' + memory.buffer.byteLength),
    imports: { wgpuSurfacePresent: (handle) => {
      calls.push('present ' + handle + ' in ' + canvasScope);
      return 1;
    } },
    dispose: () => calls.push('disposed'),
  });
  try {
    const status = fixture.proxy_present();
    if (status !== 1 || calls.join(',') !== 'bound 65536,created 7,present 42 in 7,disposed') {
      throw new Error('present returned ' + status + ', calls ' + calls.join(', '));
    }
    postMessage([{ name, failure: null, milliseconds: performance.now() - started }]);
  } catch (error) {
    postMessage(failed(name, error));
  }
} else if (fixture !== null) {
  // A panic traps, which ends every test at once.
  postMessage(await fixture.run().catch((error) => failed('running the fixture', error)));
}
