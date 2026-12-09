#!/bin/bash
log() {
    local level=$1
    shift
    echo "[$level] $*" >&2
}
log info "workspace ready"
