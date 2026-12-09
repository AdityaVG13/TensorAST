import { useRef, useEffect } from "react";
export function FocusedInput() {
    const input = useRef<HTMLInputElement>(null);
    useEffect(() => { input.current?.focus(); }, []);
    return <input ref={input} placeholder="Type a command" />;
}
