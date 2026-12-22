#pragma once
#include <rocksdb/c.h>

extern "C" rocksdb_env_t* bd_contained_env(const char* root) noexcept;
extern "C" bool bd_path_allowed(const char* root, const char* path) noexcept;
