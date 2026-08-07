/* JSON-RPC client — speaks the same protocol as MCP clients via POST /rpc */

import { adminHeaders, dataHeaders } from "./auth";

let _nextId = 1;

export class RpcError extends Error {
  constructor(
    public code: number,
    message: string,
  ) {
    super(message);
    this.name = "RpcError";
  }
}

export interface CallToolOptions {
  /** True for admin tools (admin_*) — attaches x-admin-key instead of the
   * department access key. */
  admin?: boolean;
}

export async function callTool<T = unknown>(
  name: string,
  args: Record<string, unknown> = {},
  opts: CallToolOptions = {},
): Promise<T> {
  const headers = opts.admin ? adminHeaders() : dataHeaders();
  const res = await fetch("/rpc", {
    method: "POST",
    headers: { "Content-Type": "application/json", ...headers },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: _nextId++,
      method: "tools/call",
      params: { name, arguments: args },
    }),
  });

  if (!res.ok) {
    throw new RpcError(-1, `HTTP ${res.status}: ${res.statusText}`);
  }

  const json = await res.json();

  if (json.error) {
    throw new RpcError(json.error.code ?? -1, json.error.message ?? "unknown");
  }

  /* MCP tool results are wrapped: { result: { content: [{ text: "..." }] } } */
  const text = json?.result?.content?.[0]?.text;
  if (text === undefined) {
    return json.result as T;
  }

  return JSON.parse(text) as T;
}
