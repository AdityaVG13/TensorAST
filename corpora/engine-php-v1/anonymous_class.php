<?php
$logger = new class implements Stringable {
    private array $messages = [];
    public function append(string $text): void { $this->messages[] = $text; }
    public function __toString(): string { return implode(', ', $this->messages); }
};
