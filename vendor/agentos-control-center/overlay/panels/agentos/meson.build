# AgentOS System Update panel — drop into gnome-control-center panels/agentos/
# after fetch-upstream (see vendor/agentos-control-center/README.md).

cappletname = 'agentos'
panels_list += cappletname

resource_data = files('cc-agentos-panel.ui')

sources = files(
  'cc-agentos-panel.c',
)

sources += gnome.compile_resources(
  'cc-' + cappletname + '-resources',
  cappletname + '.gresource.xml',
  c_name: 'cc_' + cappletname,
  dependencies: resource_data,
  export: true,
)

deps = common_deps + [
  dependency('libadwaita-1'),
]

panels_libs += static_library(
  cappletname,
  sources: sources,
  include_directories: [ top_inc, common_inc ],
  dependencies: deps,
  c_args: cflags + [
    '-DGNOMELOCALEDIR="@0@"'.format(control_center_localedir),
  ],
)

install_data(
  'gnome-agentos-panel.desktop',
  install_dir: control_center_desktopdir,
)
