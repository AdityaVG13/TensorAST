import * as React from "react";
type Props = { label: string; disabled?: boolean; onClick(): void };
export function Button({ label, disabled = false, onClick }: Props) {
    return <button disabled={disabled} onClick={onClick}>{label}</button>;
}
