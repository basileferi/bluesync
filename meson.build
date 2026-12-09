project(
  'bluesync',
  version: '1.2.0',
  license: 'Apache-2.0',
  meson_version: '>= 1.0.0',
)

i18n = import('i18n')
gnome = import('gnome')

application_id = 'io.github.basileferi.Bluesync'

dependency('gtk4', version: '>= 4.16')
dependency('libadwaita-1', version: '>= 1.6')
if host_machine.system() != 'darwin'
  dependency('libpulse', version: '>= 15.0')
  dependency('libpulse-mainloop-glib', version: '>= 15.0')
endif

cargo = find_program('cargo')

prefix = get_option('prefix')
bindir = prefix / get_option('bindir')
datadir = prefix / get_option('datadir')
localedir = prefix / get_option('localedir')

subdir('data')
subdir('po')
subdir('src')

gnome.post_install(
  gtk_update_icon_cache: true,
  # Desktop entries are a freedesktop.org thing; macOS has no such database.
  update_desktop_database: host_machine.system() != 'darwin',
)
