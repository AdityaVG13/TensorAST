<?php
enum Mode: string {
    case Read = 'read';
    case Write = 'write';
    public function writable(): bool { return $this === self::Write; }
}
