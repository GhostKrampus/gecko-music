import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'src/rust/api/core.dart' as core;
import 'src/rust/api/library.dart' as lib;
import 'store/store.dart';
import 'store/store_screen.dart';

/// The official Local Library package.
const localLibraryId = 'app.gecko.local-library';

/// Temporary library browser for testing the store, the Local Library
/// package and playback. The real screens arrive as the official Screens
/// .gko, drawn by the view engine.
class LibraryScreen extends StatefulWidget {
  const LibraryScreen({super.key});

  @override
  State<LibraryScreen> createState() => _LibraryScreenState();
}

class _LibraryScreenState extends State<LibraryScreen> {
  static const _shell = MethodChannel('app.gecko/shell');
  String? _artDir;
  String? _scanState;
  bool _scanning = false;
  int _version = 0;
  StreamSubscription<String>? _events;

  @override
  void initState() {
    super.initState();
    lib.libraryArtworkDir().then((d) => setState(() => _artDir = d));
    _events = core.coreEvents().listen((e) {
      if (e.contains('library_changed') && mounted) setState(() => _version++);
    });
  }

  @override
  void dispose() {
    _events?.cancel();
    super.dispose();
  }

  Future<void> _scan() async {
    setState(() {
      _scanning = true;
      _scanState = 'Asking for access to music…';
    });
    try {
      final granted = await _shell.invokeMethod<bool>('requestAudioPermission') ?? false;
      if (!granted) {
        setState(() => _scanState = 'Gecko needs access to music files to scan them.');
        return;
      }
      final roots = (await _shell.invokeListMethod<String>('storageRoots')) ?? const [];
      setState(() => _scanState = 'Scanning ${roots.join(', ')}…');
      final pkg = await GkoStore.find(localLibraryId);
      if (pkg == null) {
        setState(() => _scanState = 'Install Local Library from the Store to scan this phone.');
        if (mounted) _offerStore();
        return;
      }
      final s = await lib.libraryScan(packageDir: pkg.dir, trustedKeys: trustedKeys, roots: roots);
      setState(() => _scanState = '${s.tracks} tracks · ${s.added} new, ${s.updated} changed, '
          '${s.removed} removed · ${s.files} files looked at'
          '${s.errors > BigInt.zero ? ' · ${s.errors} unreadable' : ''}');
    } catch (e) {
      setState(() => _scanState = 'Scan failed: $e');
    } finally {
      if (mounted) setState(() => _scanning = false);
    }
  }

  void _offerStore() {
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(
      content: const Text('Local Library is a separate package.'),
      action: SnackBarAction(
        label: 'Get it',
        onPressed: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const StoreScreen(kind: 'Library'))),
      ),
    ));
  }

  @override
  Widget build(BuildContext context) {
    return DefaultTabController(
      length: 3,
      child: Scaffold(
        appBar: AppBar(
          title: const Text('Library'),
          actions: [
            IconButton(
              tooltip: 'Search',
              icon: const Icon(Icons.search),
              onPressed: () => Navigator.of(context).push(MaterialPageRoute(
                builder: (_) => _SearchPage(artDir: _artDir),
              )),
            ),
            IconButton(
              tooltip: 'Scan device',
              icon: _scanning
                  ? const SizedBox.square(dimension: 20, child: CircularProgressIndicator(strokeWidth: 2))
                  : const Icon(Icons.refresh),
              onPressed: _scanning ? null : _scan,
            ),
          ],
          bottom: const TabBar(tabs: [Tab(text: 'Albums'), Tab(text: 'Artists'), Tab(text: 'Tracks')]),
        ),
        body: Column(children: [
          if (_scanState != null)
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 0),
              child: Text(_scanState!, style: Theme.of(context).textTheme.bodySmall),
            ),
          Expanded(
            child: TabBarView(children: [
              _NodeList(key: ValueKey('albums$_version'), nodeId: 'albums', artDir: _artDir, grid: true),
              _NodeList(key: ValueKey('artists$_version'), nodeId: 'artists', artDir: _artDir),
              _NodeList(key: ValueKey('tracks$_version'), nodeId: 'tracks', artDir: _artDir),
            ]),
          ),
        ]),
      ),
    );
  }
}

/// A paged list (or grid) of a browse node's children.
class _NodeList extends StatefulWidget {
  const _NodeList({super.key, required this.nodeId, required this.artDir, this.grid = false});
  final String nodeId;
  final String? artDir;
  final bool grid;

  @override
  State<_NodeList> createState() => _NodeListState();
}

class _NodeListState extends State<_NodeList> {
  static const _page = 200;
  final List<lib.LibraryNode> _items = [];
  int _total = -1;
  bool _loading = false;
  String? _error;

  @override
  void initState() {
    super.initState();
    _more();
  }

  Future<void> _more() async {
    if (_loading || (_total >= 0 && _items.length >= _total)) return;
    _loading = true;
    try {
      final p = await lib.libraryBrowse(
        nodeId: widget.nodeId,
        offset: BigInt.from(_items.length),
        limit: BigInt.from(_page),
      );
      if (!mounted) return;
      setState(() {
        _items.addAll(p.children);
        _total = p.total.toInt();
      });
    } catch (e) {
      if (mounted) setState(() => _error = '$e');
    } finally {
      _loading = false;
    }
  }

  void _open(lib.LibraryNode n, int index) {
    if (n.browsable) {
      Navigator.of(context).push(MaterialPageRoute(
        builder: (_) => NodePage(node: n, artDir: widget.artDir),
      ));
    } else {
      // A track in the Tracks list: play the whole list from here.
      lib.libraryPlay(nodeId: widget.nodeId, start: index);
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_error != null) return Center(child: Text(_error!));
    if (_total == 0) {
      return const Center(child: Text('Nothing here yet. Tap refresh to scan your music.'));
    }
    if (widget.grid) {
      return GridView.builder(
        padding: const EdgeInsets.all(12),
        gridDelegate: const SliverGridDelegateWithMaxCrossAxisExtent(
          maxCrossAxisExtent: 180,
          mainAxisSpacing: 12,
          crossAxisSpacing: 12,
          childAspectRatio: 0.72,
        ),
        itemCount: _items.length,
        itemBuilder: (context, i) {
          if (i > _items.length - 20) _more();
          final n = _items[i];
          return InkWell(
            onTap: () => _open(n, i),
            borderRadius: BorderRadius.circular(8),
            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
              AspectRatio(aspectRatio: 1, child: Artwork(name: n.artwork, dir: widget.artDir, size: 180)),
              const SizedBox(height: 6),
              Text(n.title, maxLines: 1, overflow: TextOverflow.ellipsis),
              Text(
                [n.subtitle, n.quality].whereType<String>().join(' · '),
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: Theme.of(context).textTheme.bodySmall,
              ),
            ]),
          );
        },
      );
    }
    return ListView.builder(
      itemCount: _items.length,
      itemBuilder: (context, i) {
        if (i > _items.length - 20) _more();
        return NodeTile(node: _items[i], artDir: widget.artDir, onTap: () => _open(_items[i], i));
      },
    );
  }
}

/// An album or artist: header, play button and children.
class NodePage extends StatefulWidget {
  const NodePage({super.key, required this.node, required this.artDir});
  final lib.LibraryNode node;
  final String? artDir;

  @override
  State<NodePage> createState() => _NodePageState();
}

class _NodePageState extends State<NodePage> {
  lib.LibraryPage? _page;

  @override
  void initState() {
    super.initState();
    lib
        .libraryBrowse(nodeId: widget.node.id, offset: BigInt.zero, limit: BigInt.from(1000))
        .then((p) => setState(() => _page = p));
  }

  @override
  Widget build(BuildContext context) {
    final n = _page?.node ?? widget.node;
    final text = Theme.of(context).textTheme;
    final children = _page?.children ?? const [];
    return Scaffold(
      appBar: AppBar(title: Text(n.title)),
      body: ListView(children: [
        Padding(
          padding: const EdgeInsets.all(16),
          child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
            SizedBox.square(dimension: 128, child: Artwork(name: n.artwork, dir: widget.artDir, size: 256)),
            const SizedBox(width: 16),
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text(n.title, style: text.titleLarge),
                if (n.subtitle != null) Text(n.subtitle!, style: text.bodyMedium),
                if (n.quality != null) ...[const SizedBox(height: 4), QualityBadge(n.quality!)],
                const SizedBox(height: 12),
                FilledButton.icon(
                  onPressed: () => lib.libraryPlay(nodeId: n.id, start: 0),
                  icon: const Icon(Icons.play_arrow),
                  label: const Text('Play'),
                ),
              ]),
            ),
          ]),
        ),
        for (final (i, c) in children.indexed)
          NodeTile(
            node: c,
            artDir: widget.artDir,
            leadingNumber: c.browsable ? null : i + 1,
            onTap: () => c.browsable
                ? Navigator.of(context).push(MaterialPageRoute(
                    builder: (_) => NodePage(node: c, artDir: widget.artDir),
                  ))
                : lib.libraryPlay(nodeId: n.id, start: i),
          ),
      ]),
    );
  }
}

class _SearchPage extends StatefulWidget {
  const _SearchPage({required this.artDir});
  final String? artDir;

  @override
  State<_SearchPage> createState() => _SearchPageState();
}

class _SearchPageState extends State<_SearchPage> {
  List<lib.LibraryNode> _results = const [];
  Timer? _debounce;

  void _query(String q) {
    _debounce?.cancel();
    _debounce = Timer(const Duration(milliseconds: 200), () async {
      final r = q.trim().isEmpty ? const <lib.LibraryNode>[] : await lib.librarySearch(query: q, limit: 50);
      if (mounted) setState(() => _results = r);
    });
  }

  @override
  void dispose() {
    _debounce?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: TextField(
          autofocus: true,
          decoration: const InputDecoration(hintText: 'Artists, albums, tracks', border: InputBorder.none),
          onChanged: _query,
        ),
      ),
      body: ListView(children: [
        for (final n in _results)
          NodeTile(
            node: n,
            artDir: widget.artDir,
            onTap: () => n.browsable
                ? Navigator.of(context).push(MaterialPageRoute(
                    builder: (_) => NodePage(node: n, artDir: widget.artDir),
                  ))
                : lib.libraryPlay(nodeId: n.id, start: 0),
          ),
      ]),
    );
  }
}

class NodeTile extends StatelessWidget {
  const NodeTile({super.key, required this.node, required this.artDir, required this.onTap, this.leadingNumber});
  final lib.LibraryNode node;
  final String? artDir;
  final VoidCallback onTap;
  final int? leadingNumber;

  @override
  Widget build(BuildContext context) {
    final d = node.durationMs;
    return ListTile(
      onTap: onTap,
      leading: leadingNumber != null
          ? SizedBox(width: 32, child: Center(child: Text('$leadingNumber')))
          : SizedBox.square(dimension: 48, child: Artwork(name: node.artwork, dir: artDir, size: 96)),
      title: Text(node.title, maxLines: 1, overflow: TextOverflow.ellipsis),
      subtitle: node.subtitle == null ? null : Text(node.subtitle!, maxLines: 1, overflow: TextOverflow.ellipsis),
      trailing: Row(mainAxisSize: MainAxisSize.min, children: [
        if (node.quality != null) QualityBadge(node.quality!),
        if (d != null && !node.browsable) ...[
          const SizedBox(width: 8),
          Text(_fmt(d.toInt())),
        ],
      ]),
    );
  }

  static String _fmt(int ms) {
    final t = ms ~/ 1000;
    return '${t ~/ 60}:${(t % 60).toString().padLeft(2, '0')}';
  }
}

/// "FLAC 24/96", "DSD128": hi-res and DSD stand out.
class QualityBadge extends StatelessWidget {
  const QualityBadge(this.label, {super.key});
  final String label;

  bool get _hiRes {
    if (label.startsWith('DSD')) return true;
    final m = RegExp(r'(\d+)/(\d+(\.\d+)?)').firstMatch(label);
    if (m == null) return false;
    return int.parse(m.group(1)!) > 16 || double.parse(m.group(2)!) > 48;
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final color = _hiRes ? scheme.primary : scheme.outline;
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
      decoration: BoxDecoration(border: Border.all(color: color), borderRadius: BorderRadius.circular(4)),
      child: Text(label, style: TextStyle(color: color, fontSize: 11)),
    );
  }
}

class Artwork extends StatelessWidget {
  const Artwork({super.key, required this.name, required this.dir, required this.size});
  final String? name;
  final String? dir;

  /// Decode width in logical pixels (keeps memory low for big covers).
  final int size;

  @override
  Widget build(BuildContext context) {
    final placeholder = Container(
      decoration: BoxDecoration(
        color: Theme.of(context).colorScheme.surfaceContainerHighest,
        borderRadius: BorderRadius.circular(6),
      ),
      child: const Icon(Icons.album_outlined),
    );
    if (name == null || dir == null) return placeholder;
    final dpr = MediaQuery.devicePixelRatioOf(context);
    return ClipRRect(
      borderRadius: BorderRadius.circular(6),
      child: Image.file(
        File('$dir/$name'),
        fit: BoxFit.cover,
        cacheWidth: (size * dpr).round(),
        errorBuilder: (_, _, _) => placeholder,
      ),
    );
  }
}
