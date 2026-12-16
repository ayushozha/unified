/** What a function of a network returns: its word now, or a promise of it. */
export type Verdict<T> = T | Promise<T>;

/** A DNS question that a policy's lists did not decide. */
export interface Question {
  /**
   * The name asked about, in lower case and without the trailing dot. For a
   * question about the name of an address it is the address's reverse name,
   * such as `4.3.2.1.in-addr.arpa`.
   */
  readonly name: string;
}

/**
 * A TCP connection or a UDP flow that a policy's lists did not decide. A UDP
 * flow is what one socket sends to one address and port.
 */
export interface Connection {
  readonly transport: "tcp" | "udp";
  /** The IP address the guest connects or sends to. */
  readonly address: string;
  readonly port: number;
  /**
   * The host name the connection is for, when the policy knows it: the one
   * the guest wrote on a sniffed port, or else the one it resolved `address`
   * from.
   */
  readonly name?: string;
  /**
   * How `name` is known: `tls` or `http` when the guest wrote it on a sniffed
   * port, `dns` when the guest was answered with `address` for it.
   */
  readonly nameSource?: "tls" | "http" | "dns";
}

/**
 * Decides a DNS question. `true` or nothing lets the network under the policy
 * resolve the name, `false` refuses the question, and a list of IP addresses
 * is the answer.
 */
export type ResolveFunction = (
  question: Question,
) => Verdict<boolean | void | null | readonly string[]>;

/**
 * Decides a connection. `true` or nothing lets the network under the policy
 * make it, `false` refuses it, and `{ host, port }` makes it there instead. A
 * part left out is the guest's own.
 */
export type ConnectFunction = (
  connection: Connection,
) => Verdict<boolean | void | null | { host?: string; port?: number }>;

/** Answers a request to a routed name. */
export type RouteFunction = (request: Request) => Response | Promise<Response>;

/** A function of a network, and what it is called in a log. */
export interface NamedFunction {
  readonly run: ResolveFunction | ConnectFunction | RouteFunction;
  /** As in "a policy's `resolve` function". */
  readonly name: string;
}

/** A response without its body, and whether it has one to read. */
type Head = [status: number, headers: [string, string][], streamed: boolean];

/** A call the core still waits for, or reads the response of. */
interface Call {
  /** What was called, as in "the route for `api.local`". */
  readonly name: string;
  /** Settles the promise the core waits for, if it waits for one. */
  settle?: () => void;
  /** Aborts the request of a route's function. */
  abort?: AbortController;
  /** Reads the body of the response a route's function gave. */
  body?: ReadableStreamDefaultReader<unknown>;
  cancelled?: boolean;
}

/**
 * The headers that speak of the guest's connection to a route and not of its
 * request (RFC 9110, 7.6.1), with `Expect`, which the route has answered.
 */
const CONNECTION_HEADERS = [
  "connection",
  "expect",
  "keep-alive",
  "proxy-connection",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
];

/**
 * The functions of one sandbox's network, run on the thread that created the
 * sandbox: a policy's `resolve` and `connect`, and the routes that are
 * functions.
 *
 * The SDK's core calls this from a task on the same thread. It gives each call
 * a number, and each promise it is given settles with a value and never
 * rejects: a function that throws, rejects or returns what is no answer is
 * answered for here, and logged. `cancel` settles a call's promise at once,
 * because the core has stopped waiting for it. No method throws.
 */
export class NetworkFunctions {
  readonly #functions: readonly NamedFunction[];
  readonly #calls = new Map<number, Call>();
  #closed = false;

  constructor(functions: readonly NamedFunction[]) {
    this.#functions = functions;
  }

  /** `true`, `false`, or the addresses that answer the question. */
  resolve(call: number, index: number, name: string): Promise<boolean | string[]> {
    return this.#decide(call, index, (run) =>
      resolveVerdict((run as ResolveFunction)({ name })),
    );
  }

  /** `true`, `false`, or where the connection goes instead. */
  connect(
    call: number,
    index: number,
    transport: "tcp" | "udp",
    address: string,
    port: number,
    name?: string,
    nameSource?: "tls" | "http" | "dns",
  ): Promise<boolean | { host?: string; port?: number }> {
    const connection: Connection = {
      transport,
      address,
      port,
      ...(name === undefined ? {} : { name }),
      ...(nameSource === undefined ? {} : { nameSource }),
    };
    return this.#decide(call, index, (run) =>
      connectVerdict((run as ConnectFunction)(connection)),
    );
  }

  /**
   * The head of the response to a guest's request, or why there is none.
   * `body` is the core's own memory, and is only read before this returns.
   */
  request(
    call: number,
    index: number,
    method: string,
    url: string,
    headers: [string, string][],
    body: Uint8Array,
  ): Promise<Head | string> {
    const sent = new Uint8Array(body);
    const answer = async (run: NamedFunction["run"], state: Call): Promise<Head> => {
      state.abort = new AbortController();
      const request = guestRequest(method, url, headers, sent, state.abort.signal);
      const response = await (run as RouteFunction)(request);
      if (!(response instanceof Response)) {
        throw new TypeError(`a route's function returns a \`Response\`, not ${shown(response)}`);
      }
      // `Response.error()`, and what `fetch` gives when it may not show a response.
      if (response.status === 0) {
        throw new TypeError(
          `a route's function returns a response with a status, and this one is of the type "${response.type}"`,
        );
      }
      const head: Head = [response.status, responseHeaders(response), response.body !== null];
      if (state.cancelled) {
        // The guest is gone, and nobody reads the body.
        void response.body?.cancel().catch(() => {});
      } else if (response.body === null) {
        this.#calls.delete(call);
      } else {
        // The call goes on until the body's end.
        state.body = response.body.getReader();
      }
      return head;
    };
    return this.#start<Head | string>(call, index, "the sandbox is closed", answer, (why) => why);
  }

  /**
   * The next bytes of the body of the response `request` gave, `null` at the
   * body's end, or why the body failed.
   */
  read(call: number): Promise<Uint8Array | null | string> {
    const state = this.#calls.get(call);
    const body = state?.body;
    if (!state || !body) return Promise.resolve("the response's body is gone");
    const failed = (error: unknown) =>
      this.#failed(call, state, `the body that ${state.name} answered with failed`, error);
    const piece = body.read().then(({ done, value }): Uint8Array | null | string => {
      if (done) {
        if (this.#calls.get(call) === state) this.#calls.delete(call);
        return null;
      }
      if (value instanceof Uint8Array) return value;
      void body.cancel().catch(() => {});
      return failed(
        new TypeError(`a response's body is a stream of bytes, and this one gave ${shown(value)}`),
      );
    }, failed);
    return this.#wait(state, null, piece);
  }

  /** Nobody waits for `call` anymore. Its request, if it has one, is aborted. */
  cancel(call: number): void {
    const state = this.#calls.get(call);
    if (!state) return;
    this.#calls.delete(call);
    state.cancelled = true;
    state.abort?.abort();
    void state.body?.cancel().catch(() => {});
    state.settle?.();
  }

  /** The sandbox closed: its calls are cancelled, and it makes no more. */
  close(): void {
    this.#closed = true;
    for (const call of [...this.#calls.keys()]) this.cancel(call);
  }

  /** The word of a policy's function, which refuses when the function fails. */
  #decide<T>(
    call: number,
    index: number,
    ask: (run: NamedFunction["run"]) => Promise<T>,
  ): Promise<T | false> {
    const decide = async (run: NamedFunction["run"]): Promise<T | false> => {
      const word = await ask(run);
      this.#calls.delete(call);
      return word;
    };
    return this.#start<T | false>(call, index, false, decide, () => false);
  }

  /**
   * Runs `work` with the function at `index`, as `call`, and settles with its
   * answer: with `closed` when the sandbox has closed or the call is
   * cancelled, and with `failed` of the reason when `work` fails.
   */
  #start<T>(
    call: number,
    index: number,
    closed: T,
    work: (run: NamedFunction["run"], state: Call) => Promise<T>,
    failed: (why: string) => T,
  ): Promise<T> {
    const named = this.#functions[index];
    if (this.#closed || !named) return Promise.resolve(closed);
    const state: Call = { name: named.name };
    this.#calls.set(call, state);
    // `work` runs inside a promise, so a function that throws is caught with
    // one that rejects.
    const answer = (async () => work(named.run, state))().catch((error: unknown) =>
      failed(this.#failed(call, state, `${named.name} failed`, error)),
    );
    return this.#wait(state, closed, answer);
  }

  /** What `work` settles with, or `cancelled` once the call is cancelled. */
  #wait<T>(state: Call, cancelled: T, work: Promise<T>): Promise<T> {
    return new Promise<T>((settle) => {
      state.settle = () => settle(cancelled);
      void work.then(settle);
    });
  }

  /** Forgets a call that failed and logs why, unless nobody waits for it. */
  #failed(call: number, state: Call, what: string, error: unknown): string {
    if (this.#calls.get(call) === state) this.#calls.delete(call);
    if (!state.cancelled) console.error(what, error);
    return error instanceof Error ? `${error.name}: ${error.message}` : String(error);
  }
}

/** A guest's request as a route's function is given it. */
function guestRequest(
  method: string,
  url: string,
  headers: [string, string][],
  body: Uint8Array<ArrayBuffer>,
  signal: AbortSignal,
): Request {
  const connection = new Set(CONNECTION_HEADERS);
  for (const [name, value] of headers) {
    if (name !== "connection") continue;
    for (const listed of value.split(",")) connection.add(listed.trim().toLowerCase());
  }
  const kept = new Headers();
  for (const [name, value] of headers) {
    if (!connection.has(name)) kept.append(name, value);
  }
  return new Request(url, {
    method,
    headers: kept,
    signal,
    ...(body.byteLength > 0 ? { body } : {}),
  });
}

/** The headers of a response that describe the body the guest is given. */
function responseHeaders(response: Response): [string, string][] {
  const headers = [...response.headers];
  // `fetch` decodes the body of a response it received, and leaves the headers
  // that describe the encoded one.
  if (response.type !== "default" && response.headers.has("content-encoding")) {
    return headers.filter(([name]) => name !== "content-encoding" && name !== "content-length");
  }
  return headers;
}

async function resolveVerdict(
  returned: ReturnType<ResolveFunction>,
): Promise<boolean | string[]> {
  const word: unknown = await returned;
  if (word === undefined || word === null || word === true) return true;
  if (word === false) return false;
  if (Array.isArray(word) && word.every((address) => typeof address === "string")) {
    return [...word] as string[];
  }
  throw new TypeError(
    `\`resolve\` returns true, false, nothing or a list of IP addresses, not ${shown(word)}`,
  );
}

async function connectVerdict(
  returned: ReturnType<ConnectFunction>,
): Promise<boolean | { host?: string; port?: number }> {
  const word: unknown = await returned;
  if (word === undefined || word === null || word === true) return true;
  if (word === false) return false;
  if (
    typeof word !== "object" || Array.isArray(word) ||
    Object.keys(word).some((part) => part !== "host" && part !== "port")
  ) {
    throw new TypeError(
      "`connect` returns true, false, nothing or where to connect instead, " +
        `as in { host: "proxy.internal", port: 3128 }, not ${shown(word)}`,
    );
  }
  const { host, port } = word as { host?: unknown; port?: unknown };
  if (host !== undefined && typeof host !== "string") {
    throw new TypeError(`\`host\` is a name or an IP address, not ${shown(host)}`);
  }
  if (port !== undefined && (!Number.isInteger(port) || (port as number) < 1 || (port as number) > 65535)) {
    throw new RangeError(`\`port\` is a port from 1 to 65535, not ${shown(port)}`);
  }
  return {
    ...(host === undefined ? {} : { host }),
    ...(port === undefined ? {} : { port: port as number }),
  };
}

/** A value in few words, for a message. */
function shown(value: unknown): string {
  let text: string;
  try {
    text = typeof value === "function" ? "a function" : (JSON.stringify(value) ?? String(value));
  } catch {
    text = String(value);
  }
  return text.length > 80 ? `${text.slice(0, 77)}...` : text;
}
