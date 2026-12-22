// Messages use the Anthropic Messages format, which Claude, MiniMax, DeepSeek,
// GLM and Kimi all accept through their Anthropic-compatible endpoints.
// Blocks we don't interpret (thinking, redacted_thinking, ...) are kept as-is:
// reasoning models degrade if their thinking is dropped between tool calls.

export type TextBlock = { type: "text"; text: string };
export type ToolUseBlock = { type: "tool_use"; id: string; name: string; input: unknown };
export type ToolResultBlock = {
  type: "tool_result";
  tool_use_id: string;
  content: string;
  is_error?: boolean;
};
export type OtherBlock = { type: string; [key: string]: unknown };
export type ContentBlock = TextBlock | ToolUseBlock | ToolResultBlock | OtherBlock;

export type Message = { role: "user" | "assistant"; content: string | ContentBlock[] };

export type ToolSpec = { name: string; description: string; input_schema: Record<string, unknown> };

export type Usage = { input: number; output: number };

export type ModelRequest = {
  system: string;
  messages: Message[];
  tools: ToolSpec[];
  maxTokens: number;
};

export type ModelResponse = {
  content: ContentBlock[];
  stopReason: string | null;
  usage: Usage;
};

export interface ModelClient {
  complete(req: ModelRequest): Promise<ModelResponse>;
}
