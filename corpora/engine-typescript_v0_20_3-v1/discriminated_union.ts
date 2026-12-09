type Result<T> = { ok: true; value: T } | { ok: false; error: Error };
export function unwrap<T>(result: Result<T>): T {
    if (result.ok) return result.value;
    throw result.error;
}
