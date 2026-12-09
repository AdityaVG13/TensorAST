<?php
interface Resource { public function name(): string; }
trait Named {
    protected string $label = 'resource';
    public function name(): string { return $this->label; }
}
class FileResource implements Resource { use Named; }
