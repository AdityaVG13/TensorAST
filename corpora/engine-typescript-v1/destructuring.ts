export function summarize({ name, values = [] }: { name: string; values?: number[] }) {
    const [head = 0, ...tail] = values;
    return { name, head, size: tail.length + 1 };
}
