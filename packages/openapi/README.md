# openapi

Bounded, deterministic OpenAPI 3.1 / 3.0 parser and typed Carrot HTTP client generator (issue #1833).

## Scope

- Parses local OpenAPI 3.1 (`3.1.*`) and 3.0 (`3.0.*`) JSON specifications using Carrot's official `json` package (`parse_spec`).
- Resolves local RFC 6901 JSON Pointer `$ref` references (`#/...`) with explicit cycle detection (`OpenApiError.RefCycle`).
- Rejects any remote or external `$ref` (`http://`, `https://`, `file://`, relative file paths) immediately with `OpenApiError.RemoteRefRejected` — no implicit network or filesystem fetching.
- Generates deterministic, edition-2027 Carrot client source code (`generate_client`) usable from `build.ct` or library code:
  - Sorted `Serialize, Deserialize` structs for component schemas (with `#[rename("...")]` for wire-name fidelity and `Option<T>` for optional fields).
  - Typed client struct holding `base_url`, `http.Client`, and an explicit `AuthConfig` hook (`None`, `Bearer`, `Header`) that never hardcodes or logs credentials.
  - Typed `GET`, `POST`, `PUT`, `PATCH`, and `DELETE` operation methods with `std.encoding.url_encode` path interpolation and query encoding, typed JSON request/response handling, and typed `ClientError`.

## Example

```carrot
use openapi.{CodegenOptions, generate_client, parse_spec}

fn main(): Result<()> {
    let spec_json = r#"{
        "openapi": "3.1.0",
        "info": { "title": "Mini", "version": "1.0.0" },
        "paths": {
            "/ping": {
                "get": {
                    "operationId": "ping",
                    "responses": {
                        "200": {
                            "description": "ok",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Pong" } } }
                        }
                    }
                }
            }
        },
        "components": {
            "schemas": {
                "Pong": {
                    "type": "object",
                    "required": ["ok"],
                    "properties": { "ok": { "type": "boolean" } }
                }
            }
        }
    }"#
    let spec = parse_spec(spec_json)?
    let code = generate_client(&spec, &CodegenOptions.default())?
    println("{code}")
    Result.Ok(())
}
```
