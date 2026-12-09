export abstract class Resource {
    abstract readonly name: string;
    abstract dispose(): void;
    protected constructor(public readonly id: number) {}
    toString(): string { return `${this.name}:${this.id}`; }
}
