# Source-browser pnpm cache exclusion

The Code tree skips `.pnpm-store` directories at every depth before consuming
the global source-file budget. The regression test starts one slot below that
budget and proves that `site/en.html` remains visible when a cache exists under
`frontend/`. [src: file: backend/src/api/ai_docs.rs:428-460#is_skipped_source_dir] [src: file: backend/src/api/ai_docs.rs:1012-1015#is_skipped_source_dir@use] [src: file: backend/src/api/ai_docs.rs:1958-1978#source_tree_skips_nested_pnpm_store_before_applying_file_cap]
