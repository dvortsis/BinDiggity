#include "contained_fs.h"

#include <rocksdb/env.h>
#include <rocksdb/file_system.h>
#include <rocksdb/version.h>

#include <algorithm>
#include <memory>
#include <string>
#include <vector>

// The C API does not have a custom Env constructor. This is the C handle
// definition from db/c.cc in the exact version pinned by Cargo.toml.
using ROCKSDB_NAMESPACE::Env;
static_assert(ROCKSDB_MAJOR == 11 && ROCKSDB_MINOR == 8 && ROCKSDB_PATCH == 1);
struct rocksdb_env_t {
  Env* rep;
  bool is_default;
};

namespace {
using namespace ROCKSDB_NAMESPACE;

class ContainedFileSystem final : public FileSystemWrapper {
 public:
  explicit ContainedFileSystem(const char* root)
      : FileSystemWrapper(FileSystem::Default()), root_(root) {}
  const char* Name() const override { return "BinDiggityContainedFS"; }

  IOStatus NewSequentialFile(const std::string& path, const FileOptions& file,
                             std::unique_ptr<FSSequentialFile>* out,
                             IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->NewSequentialFile(path, file, out, dbg);
  }

  IOStatus NewRandomAccessFile(const std::string& path, const FileOptions& file,
                               std::unique_ptr<FSRandomAccessFile>* out,
                               IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->NewRandomAccessFile(path, file, out, dbg);
  }

  IOStatus NewRandomRWFile(const std::string& path, const FileOptions& file,
                           std::unique_ptr<FSRandomRWFile>* out,
                           IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->NewRandomRWFile(path, file, out, dbg);
  }

  IOStatus NewWritableFile(const std::string& path, const FileOptions& file,
                           std::unique_ptr<FSWritableFile>* out,
                           IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->NewWritableFile(path, file, out, dbg);
  }

  IOStatus ReopenWritableFile(const std::string& path, const FileOptions& file,
                              std::unique_ptr<FSWritableFile>* out,
                              IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->ReopenWritableFile(path, file, out, dbg);
  }

  IOStatus ReuseWritableFile(const std::string& path, const std::string& other,
                             const FileOptions& file,
                             std::unique_ptr<FSWritableFile>* out,
                             IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    if (!allowed(other)) return denied(other);
    return target()->ReuseWritableFile(path, other, file, out, dbg);
  }

  IOStatus NewMemoryMappedFileBuffer(
      const std::string& path,
      std::unique_ptr<MemoryMappedFileBuffer>* out) override {
    if (!allowed(path)) return denied(path);
    return target()->NewMemoryMappedFileBuffer(path, out);
  }

  IOStatus FileExists(const std::string& path, const IOOptions& io,
                      IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->FileExists(path, io, dbg);
  }

  IOStatus DeleteFile(const std::string& path, const IOOptions& io,
                      IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->DeleteFile(path, io, dbg);
  }

  IOStatus CreateDir(const std::string& path, const IOOptions& io,
                     IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->CreateDir(path, io, dbg);
  }

  IOStatus CreateDirIfMissing(const std::string& path, const IOOptions& io,
                              IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->CreateDirIfMissing(path, io, dbg);
  }

  IOStatus DeleteDir(const std::string& path, const IOOptions& io,
                     IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->DeleteDir(path, io, dbg);
  }

  IOStatus NewDirectory(const std::string& path, const IOOptions& io,
                        std::unique_ptr<FSDirectory>* out,
                        IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->NewDirectory(path, io, out, dbg);
  }

  IOStatus GetFileSize(const std::string& path, const IOOptions& io,
                       uint64_t* size, IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->GetFileSize(path, io, size, dbg);
  }

  IOStatus GetFileModificationTime(const std::string& path, const IOOptions& io,
                                   uint64_t* time,
                                   IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->GetFileModificationTime(path, io, time, dbg);
  }

  IOStatus GetAbsolutePath(const std::string& path, const IOOptions& io,
                           std::string* out, IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->GetAbsolutePath(path, io, out, dbg);
  }

  IOStatus NumFileLinks(const std::string& path, const IOOptions& io,
                        uint64_t* count, IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->NumFileLinks(path, io, count, dbg);
  }

  IOStatus LockFile(const std::string& path, const IOOptions& io,
                    FileLock** lock, IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->LockFile(path, io, lock, dbg);
  }

  IOStatus NewLogger(const std::string& path, const IOOptions& io,
                     std::shared_ptr<Logger>* out,
                     IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->NewLogger(path, io, out, dbg);
  }

  IOStatus GetFreeSpace(const std::string& path, const IOOptions& io,
                        uint64_t* bytes, IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->GetFreeSpace(path, io, bytes, dbg);
  }

  IOStatus IsDirectory(const std::string& path, const IOOptions& io, bool* out,
                       IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->IsDirectory(path, io, out, dbg);
  }

  IOStatus LinkFile(const std::string& path, const std::string& other,
                    const IOOptions& io, IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    if (!allowed(other)) return denied(other);
    return target()->LinkFile(path, other, io, dbg);
  }

  IOStatus RenameFile(const std::string& path, const std::string& other,
                      const IOOptions& io, IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    if (!allowed(other)) return denied(other);
    return target()->RenameFile(path, other, io, dbg);
  }

  IOStatus AreFilesSame(const std::string& path, const std::string& other,
                        const IOOptions& io, bool* out,
                        IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    if (!allowed(other)) return denied(other);
    return target()->AreFilesSame(path, other, io, out, dbg);
  }

  IOStatus Truncate(const std::string& path, size_t size, const IOOptions& io,
                    IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->Truncate(path, size, io, dbg);
  }

  IOStatus SyncFile(const std::string& path, const FileOptions& file,
                    const IOOptions& io, bool fsync,
                    IODebugContext* dbg) override {
    if (!allowed(path)) return denied(path);
    return target()->SyncFile(path, file, io, fsync, dbg);
  }

  IOStatus GetChildren(const std::string& dir, const IOOptions& io,
                       std::vector<std::string>* out,
                       IODebugContext* dbg) override {
    if (!allowed(dir)) return denied(dir);
    std::vector<std::string> entries;
    auto status = target()->GetChildren(dir, io, &entries, dbg);
    if (!status.ok()) return status;
    std::erase_if(entries, [](const std::string& name) {
      return name == "." || name == "..";
    });
    for (const auto& name : entries) {
      const auto path = dir + "/" + name;
      if (!allowed(path)) return denied(path);
    }
    out->swap(entries);
    return IOStatus::OK();
  }

  IOStatus GetChildrenFileAttributes(const std::string& dir,
                                     const IOOptions& io,
                                     std::vector<FileAttributes>* out,
                                     IODebugContext* dbg) override {
    // The base implementation dispatches back through our checked listing and
    // GetFileSize, instead of stat'ing entries inside the underlying FS.
    return FileSystem::GetChildrenFileAttributes(dir, io, out, dbg);
  }

  Status RegisterDbPaths(const std::vector<std::string>& paths) override {
    for (const auto& path : paths)
      if (!allowed(path)) return denied(path);
    return target()->RegisterDbPaths(paths);
  }
  Status UnregisterDbPaths(const std::vector<std::string>& paths) override {
    for (const auto& path : paths)
      if (!allowed(path)) return denied(path);
    return target()->UnregisterDbPaths(paths);
  }
  IOStatus GetTestDirectory(const IOOptions&, std::string*,
                            IODebugContext*) override {
    return IOStatus::NotSupported("no external test directory");
  }
  void DiscardCacheForDirectory(const std::string& path) override {
    if (allowed(path)) target()->DiscardCacheForDirectory(path);
  }

 private:
  bool allowed(const std::string& path) const {
    return path.find('\0') == std::string::npos &&
           bd_path_allowed(root_.c_str(), path.c_str());
  }
  static IOStatus denied(const std::string& path) {
    return IOStatus::IOError("BD_UNSAFE_PATH " + path);
  }
  const std::string root_;
};
}  // namespace

extern "C" rocksdb_env_t* bd_contained_env(const char* root) noexcept {
  try {
    auto env = ROCKSDB_NAMESPACE::NewCompositeEnv(
        std::make_shared<ContainedFileSystem>(root));
    if (!env) return nullptr;
    return new rocksdb_env_t{env.release(), false};
  } catch (...) {
    return nullptr;
  }
}
