#ifndef EDITOR_VERSION
#define EDITOR_VERSION 1
#endif
#if EDITOR_VERSION >= 1
namespace editor::detail { inline constexpr int version = EDITOR_VERSION; }
#else
#error unsupported version
#endif
