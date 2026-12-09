type Unwrap<T> = T extends Promise<infer U> ? U : T;
type Pair = readonly [name: string, count: number];
export function first(pair: Pair): Unwrap<Promise<string>> { return pair[0]; }
