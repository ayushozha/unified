# wasmer-inference-bridge

Parks many worlds on one OpenAI-compatible inference server, such as vLLM or SGLang.

```rust,no_run
# async fn rollout() -> Result<(), wasmer_inference_bridge::Error> {
use wasmer_inference_bridge::{Bridge, Config, Params, Request};

let bridge = Bridge::new(Config::new("http://127.0.0.1:8000/v1"))?;
let params = Params::new(serde_json::json!({"model": "policy", "max_tokens": 64}))?;

// The world waits on the ticket. Dropping the ticket cancels the request.
let ticket = bridge.submit(Request::text(&params, "Next move?")).await?;
println!("{}", ticket.wait().await?.text);
# Ok(())
# }
```

- `submit` waits while `max_parked` requests are queued or running.
- At most `max_in_flight` prompts run on the server. Set it to the server's own batch size.
- Text and token prompts with equal `Params` share HTTP calls, up to `max_batch` prompts each. Chat requests are sent one per call.
- `Ticket::next` returns text as it arrives when `Params` has `"stream": true`. `Ticket::wait` returns the rest, the tool calls and the finish reason.
- A 429, a 503 or a failed connection is retried, because the server did not run the request. After a timeout, a dropped connection or a 500 the server may have run it, so the world gets an error and decides.
- Cancelling one world of a shared call does not stop the server from finishing that prompt. The call is closed when all its worlds are gone.

Not supported: more than one answer per prompt (`n`, `best_of`), token usage counts, and reasoning text that a server returns outside `content`.
