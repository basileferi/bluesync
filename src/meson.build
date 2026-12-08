cargo_options = [
  '--manifest-path', meson.project_source_root() / 'Cargo.toml',
  '--target-dir', meson.project_build_root() / 'target',
]
if get_option('profile') == 'release'
  cargo_options += ['--release']
  rust_target = 'release'
else
  rust_target = 'debug'
endif
if get_option('offline')
  cargo_options += ['--offline']
endif

custom_target(
  'cargo-build',
  build_by_default: true,
  build_always_stale: true,
  output: meson.project_name(),
  console: true,
  install: true,
  install_dir: bindir,
  env: {'BLUESYNC_LOCALEDIR': localedir},
  command: [
    find_program('sh'), meson.project_source_root() / 'build-aux' / 'cargo-build.sh',
    cargo, meson.project_build_root() / 'target' / rust_target / meson.project_name(),
    '@OUTPUT@', cargo_options,
  ],
)

test(
  'cargo-test',
  cargo,
  args: ['test', cargo_options],
  timeout: 600,
  env: {'BLUESYNC_LOCALEDIR': localedir},
)
