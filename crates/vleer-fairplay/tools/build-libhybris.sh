#!/usr/bin/env bash
set -euo pipefail
src="$1"; out="$2"; arch="${3:-$(uname -m)}"
mkdir -p "$out"
src="$(cd "$src" && pwd)"; out="$(cd "$out" && pwd)"
work="$(mktemp -d)"; trap 'rm -rf "$work"' EXIT

case "$arch" in
    x86_64) want=WANT_ARCH_X86_64; target=(-march=x86-64 -mtune=generic); tls=();;
    aarch64) want=WANT_ARCH_ARM64; target=(); tls=(q/tlsdesc_resolver.S);;
    *) echo "no libhybris build for $arch" >&2; exit 1;;
esac

cross=""
[ "$arch" = "$(uname -m)" ] || cross="$arch-linux-gnu-"

inc="$work/inc"
mkdir -p "$inc/cutils"
printf '#define %s 1\n' "$want" WANT_LINKER_Q HAS_ANDROID_10_0_0 > "$inc/config.h"
printf '#define ANDROID_VERSION_%s\n' 'MAJOR 10' 'MINOR 0' 'PATCH 0' > "$inc/android-config.h"
echo 'typedef struct native_handle { int version; int numFds; int numInts; int data[0]; } native_handle_t;' \
    > "$inc/cutils/native_handle.h"

common="$src/hybris/common"
flags=("${target[@]}" -fPIC -O2 -D_GNU_SOURCE "-I$src/hybris/include" "-I$common" "-I$inc")

compile() {
    local name="$1"; shift; local args=()
    while [ "$1" != -- ]; do args+=("$1"); shift; done; shift
    mkdir -p "$work/$name"
    for f in "$@"; do
        o="$work/$name/$(echo "$f" | tr / _).o"
        case "$f" in
            *.cpp) "${cross}g++" -std=gnu++11 "${flags[@]}" "${args[@]}" -c "$common/$f" -o "$o";;
            *) "${cross}gcc" "${flags[@]}" "${args[@]}" -c "$common/$f" -o "$o";;
        esac
    done
}

compile core -DWANT_LINKER_Q "-D$want" -DNO_RUNTIME_PROPERTY_CACHE "-DLINKER_PLUGIN_DIR=\"/usr/lib/libhybris/linker\"" -- \
    hooks.c hooks_shm.c strlcpy.c strlcat.c logging.c native_handle.c sysconf.c \
    legacy_properties/properties.c legacy_properties/cache.c dso_handle_counters.cpp
"${cross}g++" -shared -Wl,-soname,libhybris-core.so "$work"/core/*.o -ldl -lrt -lpthread -lm -o "$work/libhybris-core.so"

compile q "-I$common/q" "-I$common/q/bionic/libc" "-I$common/q/bionic/libc/include" \
    '-DDEFAULT_HYBRIS_LD_LIBRARY_PATH="/system/lib64"' -D_USING_LIBCXX -DTRACE_DEBUG=0 \
    -fno-stack-protector -- \
    q/{hybris_compat,dlfcn,linker_allocator,linker_block_allocator,linker,linker_cfi}.cpp \
    q/linker_{config,dlwarning,gdb_support,globals,logger,main,mapped_file_fragment}.cpp \
    q/linker_{memory,namespaces,phdr,sdk_versions,soinfo,tls,utils}.cpp q/rt.cpp \
    q/bionic/libc/bionic/{bionic_call_ifunc_resolver,bionic_elf_tls,bionic_allocator}.cpp \
    strlcpy.c strlcat.c "${tls[@]}"
"${cross}g++" -shared -Wl,-soname,q.so "$work"/q/*.o -lpthread -lsupc++ -lm -o "$work/q.so"

"${cross}strip" --strip-debug "$work/libhybris-core.so" "$work/q.so"
install -m 755 "$work/libhybris-core.so" "$out/libhybris-core.so"
install -m 644 "$work/q.so" "$out/q.so"
echo "built libhybris ($arch) in $out"
