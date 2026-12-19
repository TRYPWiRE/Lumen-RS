build.bat makes two files here the first time it runs:

  plugin_public.key   - built into Lumen; commit it.
  plugin_signing.key  - PRIVATE. Signs your plugins and app updates. Never commit or share it,
                        and back it up somewhere safe: without it, installed copies of Lumen
                        won't accept new plugins or updates from you.
