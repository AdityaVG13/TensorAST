type Config = { mode: "read" | "write"; retries: number };
export const config = { mode: "read", retries: 3 } satisfies Config;
export const commands = ["open", "close"] as const;
export type Command = typeof commands[number];
