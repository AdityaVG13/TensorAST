export class Store<T extends { id: string }> {
    private items = new Map<string, T>();
    put(value: T): this { this.items.set(value.id, value); return this; }
    get(id: string): T | undefined { return this.items.get(id); }
}
