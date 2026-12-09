type EventName = `on${Capitalize<"open" | "close">}`;
type ListenerMap = Record<EventName, (id: string) => void>;
export const listeners: ListenerMap = { onOpen(id) { console.log(id); }, onClose() {} };
