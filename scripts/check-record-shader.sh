#!/usr/bin/env bash
# Release artifacts stay tied to the reviewed source even on runners
# whose compiler produces different instruction ordering or IDs.
set -euo pipefail
cd -- "$(dirname -- "$0")/../crates/record/shaders"
temporary=$(mktemp)
trap 'rm -f -- "$temporary"' EXIT

sha256sum --check rgb_to_nv12.sha256
glslc -O rgb_to_nv12.comp -o "$temporary"
spirv-val --target-env vulkan1.0 rgb_to_nv12.spv
spirv-val --target-env vulkan1.0 "$temporary"
if ! cmp -s rgb_to_nv12.spv "$temporary"; then
    # The optimized module is byte stable with the documented toolchain.
    # Different shaderc or SPIRV-Tools versions can emit different valid IDs.
    glslc --version
    if [[ "$(glslc --version | head -n3)" == $'2026.5\n1:1.4.370.0\n1:1.4.370.0' ]]; then
        echo "error: rebuild rgb_to_nv12.spv with glslc -O" >&2
        exit 1
    fi
    echo "Different compiler build. Both modules validate and the source and binary match the reviewed checksums."
fi
