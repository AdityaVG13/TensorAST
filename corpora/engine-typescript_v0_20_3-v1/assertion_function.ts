export function assertDefined<T>(value: T): asserts value is NonNullable<T> {
    if (value === undefined || value === null) throw new Error("missing value");
}
export function name(value?: string): string { assertDefined(value); return value; }
