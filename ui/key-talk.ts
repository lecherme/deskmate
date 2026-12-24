// Does this message ask to change the API key? Checked locally, not by the model:
// it has to work when the key is broken, and a pasted key must never be sent as chat.
const KEY = String.raw`(?<![\w./-])(?:api[\s_-]?key|key|密钥)(?![\w./-])`;
const CHANGE = "换|改|设置|更新|重设|重置|重新输入|change|update|replace|reset|set";
const PATTERN = new RegExp(`(?:${CHANGE}).{0,10}${KEY}|${KEY}.{0,6}(?:${CHANGE}|过期|失效|expired)`, "i");
const SECRET = /sk-[\w-]{20,}/g;

export const hideKeys = (text: string) => text.replace(SECRET, "sk-••••");
export const hasPastedKey = (text: string) => hideKeys(text) !== text;
export const isKeyTalk = (text: string) => PATTERN.test(text) || hasPastedKey(text);
