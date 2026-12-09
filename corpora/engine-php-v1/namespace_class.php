<?php
namespace Editor\Config;
use RuntimeException;
final class Config {
    public function __construct(public readonly string $root, private int $retries = 3) {}
    public function ready(): bool { return $this->retries > 0; }
}
