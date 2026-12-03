// The Store: official .gko packages to install, update and remove.

import 'package:material_ui/material_ui.dart';

import '../packages/packages.dart';
import '../packages/settings_page.dart';
import '../src/rust/api/store.dart' as rs;
import '../ui/theme.dart';
import 'store.dart';

class StoreScreen extends StatefulWidget {
  /// Show only packages of this kind ("Players", "Library"…).
  final String? kind;
  const StoreScreen({super.key, this.kind});

  @override
  State<StoreScreen> createState() => _StoreScreenState();
}

class _StoreScreenState extends State<StoreScreen> {
  List<StoreEntry>? _index;
  List<rs.StorePackage> _installed = const [];
  String? _error;
  final Set<String> _busy = {};
  late String? _kind = widget.kind;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    setState(() => _error = null);
    try {
      _installed = await GkoStore.installed();
      await Packages.instance.refresh();
    } catch (e) {
      _error = 'Could not read installed packages: $e';
    }
    try {
      final idx = await GkoStore.fetchIndex();
      if (mounted) setState(() => _index = idx);
    } catch (e) {
      if (mounted) {
        setState(() {
          _index = const [];
          _error = 'Could not reach the store: $e';
        });
      }
    }
  }

  void _openSettings(String id) {
    final m = Packages.instance.byId(id);
    if (m == null) return;
    Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => PackageSettingsPage(package: m)));
  }

  rs.StorePackage? _have(String id) => _installed.where((p) => p.id == id).firstOrNull;

  Future<void> _run(String id, Future<void> Function() job, String done) async {
    setState(() => _busy.add(id));
    final messenger = ScaffoldMessenger.of(context);
    try {
      await job();
      _installed = await GkoStore.installed();
      await Packages.instance.refresh();
      messenger.showSnackBar(SnackBar(content: Text(done)));
    } catch (e) {
      messenger.showSnackBar(SnackBar(content: Text('$e')));
    } finally {
      if (mounted) setState(() => _busy.remove(id));
    }
  }

  @override
  Widget build(BuildContext context) {
    final idx = _index;
    final kinds = {for (final e in idx ?? const <StoreEntry>[]) e.kind}.toList()..sort();
    final shown = (idx ?? const <StoreEntry>[]).where((e) => _kind == null || e.kind == _kind).toList();
    // Installed packages the index doesn't list (removed from the store, or
    // installed from a file) still show, so they can be removed.
    final extra = _installed.where((p) => idx != null && !idx.any((e) => e.id == p.id)).toList();
    return Scaffold(
      extendBodyBehindAppBar: true,
      appBar: AppBar(
        actions: [IconButton(onPressed: _load, icon: const Icon(Icons.refresh_rounded), tooltip: 'Refresh')],
      ),
      body: GeckoBackdrop(
        child: SafeArea(
          child: idx == null
              ? const Center(child: CircularProgressIndicator())
              : RefreshIndicator(
                  onRefresh: _load,
                  child: ListView(
                    padding: const EdgeInsets.fromLTRB(16, 4, 16, 28),
                    children: [
                      Padding(
                        padding: const EdgeInsets.fromLTRB(4, 0, 4, 14),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            const Text(
                              'PACKAGES',
                              style: TextStyle(fontFamily: 'monospace', fontSize: 11, letterSpacing: 2.4, fontWeight: FontWeight.w700, color: GeckoColors.iris),
                            ),
                            const SizedBox(height: 6),
                            Text('Store', style: Theme.of(context).textTheme.displaySmall),
                            const SizedBox(height: 4),
                            const Text(
                              'Screens, looks, players, sources and more. Everything beyond playback lives here.',
                              style: TextStyle(color: GeckoColors.inkSoft),
                            ),
                          ],
                        ),
                      ),
                      if (trustedKeys.isEmpty)
                        const ListTile(
                          leading: Icon(Icons.warning_amber),
                          title: Text('This build has no signing key, so it can\'t install packages. Use a CI build.'),
                        ),
                      if (_error != null) ListTile(leading: const Icon(Icons.cloud_off), title: Text(_error!)),
                      if (kinds.length > 1)
                        Padding(
                          padding: const EdgeInsets.fromLTRB(12, 8, 12, 4),
                          child: Wrap(
                            spacing: 8,
                            children: [
                              ChoiceChip(label: const Text('All'), selected: _kind == null, onSelected: (_) => setState(() => _kind = null)),
                              for (final k in kinds) ChoiceChip(label: Text(k), selected: _kind == k, onSelected: (_) => setState(() => _kind = k)),
                            ],
                          ),
                        ),
                      for (final e in shown) _tile(e),
                      if (shown.isEmpty && _error == null) const Padding(padding: EdgeInsets.all(24), child: Text('Nothing here yet.')),
                      for (final p in extra)
                        ListTile(
                          leading: const Icon(Icons.inventory_2_outlined),
                          title: Text(p.name),
                          subtitle: Text('${p.id} · ${p.version} · not in the store'),
                          trailing: Row(mainAxisSize: MainAxisSize.min, children: [
                            if (Packages.instance.byId(p.id)?.hasSettings ?? false)
                              IconButton(tooltip: 'Settings', icon: const Icon(Icons.tune_rounded), onPressed: () => _openSettings(p.id)),
                            TextButton(
                              onPressed: _busy.contains(p.id) ? null : () => _run(p.id, () => GkoStore.remove(p.id), 'Removed ${p.name}'),
                              child: const Text('Remove'),
                            ),
                          ]),
                        ),
                    ],
                  ),
                ),
        ),
      ),
    );
  }

  Widget _tile(StoreEntry e) {
    final have = _have(e.id);
    final busy = _busy.contains(e.id);
    final update = have != null && compareVersions(e.version, have.version) > 0;
    final size = e.size > 1024 * 1024 ? '${(e.size / 1048576).toStringAsFixed(1)} MB' : '${(e.size / 1024).ceil()} KB';
    final (icon, colors) = switch (e.kind) {
      'Players' => (Icons.graphic_eq_rounded, const [GeckoColors.iris, GeckoColors.rose]),
      'Screens' => (Icons.palette_rounded, const [GeckoColors.rose, GeckoColors.ice]),
      'Widgets' => (Icons.widgets_rounded, const [GeckoColors.warn, GeckoColors.iris]),
      'Library' => (Icons.library_music_rounded, const [GeckoColors.good, GeckoColors.ice]),
      'Sources' => (Icons.cloud_rounded, const [GeckoColors.ice, GeckoColors.iris]),
      'Lyrics' => (Icons.lyrics_rounded, const [GeckoColors.warn, GeckoColors.rose]),
      _ => (Icons.extension_rounded, const [GeckoColors.muted, GeckoColors.iris]),
    };
    return Padding(
      padding: const EdgeInsets.only(bottom: 10),
      child: GlassPanel(padding: const EdgeInsets.symmetric(vertical: 6), radius: 22, child: _entryTile(e, have, busy, update, size, icon, colors)),
    );
  }

  Widget _entryTile(StoreEntry e, rs.StorePackage? have, bool busy, bool update, String size, IconData icon, List<Color> colors) {
    return ListTile(
      leading: Container(
        width: 44,
        height: 44,
        decoration: BoxDecoration(
          gradient: LinearGradient(colors: colors, begin: Alignment.topLeft, end: Alignment.bottomRight),
          borderRadius: BorderRadius.circular(14),
        ),
        child: Icon(icon, color: GeckoColors.onAccent, size: 22),
      ),
      titleTextStyle: const TextStyle(fontWeight: FontWeight.w700, fontSize: 15, color: GeckoColors.ink),
      subtitleTextStyle: const TextStyle(color: GeckoColors.inkSoft, fontSize: 12.5, height: 1.4),
      title: Text(e.name),
      subtitle: Text([if (e.description.isNotEmpty) e.description, '${e.version} · $size${have != null ? ' · installed ${have.version}' : ''}'].join('\n')),
      isThreeLine: e.description.isNotEmpty,
      trailing: busy
          ? const SizedBox.square(dimension: 24, child: CircularProgressIndicator(strokeWidth: 2))
          : Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (have != null && (Packages.instance.byId(e.id)?.hasSettings ?? false))
                  IconButton(
                    tooltip: 'Settings',
                    icon: const Icon(Icons.tune_rounded),
                    onPressed: () => _openSettings(e.id),
                  ),
                if (have != null)
                  IconButton(
                    tooltip: 'Remove',
                    icon: const Icon(Icons.delete_outline),
                    onPressed: () => _run(e.id, () => GkoStore.remove(e.id), 'Removed ${e.name}'),
                  ),
                if (have == null || update)
                  FilledButton(
                    onPressed: () async {
                      await _run(e.id, () async => GkoStore.install(e), '${update ? 'Updated' : 'Installed'} ${e.name}');
                      // A new package that needs a login or a server: ask now.
                      final m = Packages.instance.byId(e.id);
                      if (!update && mounted && m != null && (m.login != null || m.settings.any((f) => f.required))) _openSettings(e.id);
                    },
                    child: Text(update ? 'Update' : 'Install'),
                  ),
              ],
            ),
    );
  }
}
