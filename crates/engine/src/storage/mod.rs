pub mod ntfs_hardlink;

pub use ntfs_hardlink::{
    FileObjectIdentity, publish_anchored_to_dir_handle, publish_no_clobber_hardlink,
    query_file_object_identity, validate_dir_no_reparse,
};
