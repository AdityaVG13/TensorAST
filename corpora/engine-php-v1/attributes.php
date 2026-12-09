<?php
#[Attribute(Attribute::TARGET_METHOD)]
class Command { public function __construct(public string $name) {} }
class Actions {
    #[Command('open')]
    public function open(string $path): void { echo $path; }
}
