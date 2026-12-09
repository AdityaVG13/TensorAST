export function normalize(value: string): string;
export function normalize(value: string[]): string[];
export function normalize(value: string | string[]): string | string[] {
    return Array.isArray(value) ? value.map(item => item.trim()) : value.trim();
}
