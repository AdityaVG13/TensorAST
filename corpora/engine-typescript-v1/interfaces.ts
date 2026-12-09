import type { IncomingMessage } from "node:http";
export interface RequestContext { request: IncomingMessage; user?: { id: string }; }
export function identity(context: RequestContext): string {
    return context.user?.id ?? "anonymous";
}
