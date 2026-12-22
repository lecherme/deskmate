import Anthropic from "@anthropic-ai/sdk";
import type { ContentBlock, ModelClient, ModelRequest, ModelResponse } from "./types.js";

// Anthropic-compatible base URLs. The SDK appends /v1/messages itself.
// DeepSeek's is from its official docs; MiniMax's was verified live (2026-12-22,
// api.minimax.cn/anthropic works too). Kimi and GLM are unverified until first use.
export const PROVIDERS = {
  anthropic: { baseURL: "https://api.anthropic.com", keyEnv: "ANTHROPIC_API_KEY" },
  deepseek: { baseURL: "https://api.deepseek.com/anthropic", keyEnv: "DEEPSEEK_API_KEY" },
  kimi: { baseURL: "https://api.moonshot.cn/anthropic", keyEnv: "KIMI_API_KEY" },
  glm: { baseURL: "https://open.bigmodel.cn/api/anthropic", keyEnv: "GLM_API_KEY" },
  minimax: { baseURL: "https://api.minimaxi.com/anthropic", keyEnv: "MINIMAX_API_KEY" },
} as const;

export type ProviderName = keyof typeof PROVIDERS;

export class AnthropicCompatClient implements ModelClient {
  private client: Anthropic;

  constructor(private opts: { baseURL: string; apiKey: string; model: string }) {
    this.client = new Anthropic({ baseURL: opts.baseURL, apiKey: opts.apiKey });
  }

  async complete(req: ModelRequest): Promise<ModelResponse> {
    const res = await this.client.messages.create({
      model: this.opts.model,
      system: req.system,
      max_tokens: req.maxTokens,
      // Our types mirror the SDK's wire format; the casts avoid coupling to SDK type names.
      messages: req.messages as Anthropic.MessageParam[],
      tools: req.tools as Anthropic.Tool[],
    });
    return {
      content: res.content as unknown as ContentBlock[],
      stopReason: res.stop_reason,
      usage: { input: res.usage.input_tokens, output: res.usage.output_tokens },
    };
  }
}

export function clientFor(provider: ProviderName, model: string): ModelClient {
  const p = PROVIDERS[provider];
  const apiKey = process.env[p.keyEnv];
  if (!apiKey) throw new Error(`${p.keyEnv} is not set`);
  return new AnthropicCompatClient({ baseURL: p.baseURL, apiKey, model });
}
