// A package's settings page, drawn from its gko.json: fields, a login
// button for browser logins, and its actions (test, sync…).

import 'package:material_ui/material_ui.dart';

import '../ui/theme.dart';
import 'packages.dart';
import 'schema.dart';
import 'capabilities.dart';

class PackageSettingsPage extends StatefulWidget {
  final PackageManifest package;
  const PackageSettingsPage({super.key, required this.package});

  @override
  State<PackageSettingsPage> createState() => _PackageSettingsPageState();
}

class _PackageSettingsPageState extends State<PackageSettingsPage> {
  PackageManifest get p => widget.package;
  final Map<String, Object?> _values = {};
  final Map<String, TextEditingController> _text = {};
  Set<String> _secretsSet = const {};
  bool _loaded = false;
  bool _dirty = false;
  String? _busy;
  String? _status;
  bool _statusBad = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    for (final c in _text.values) {
      c.dispose();
    }
    super.dispose();
  }

  Future<void> _load() async {
    final values = await Packages.instance.settings(p);
    final secrets = await Packages.instance.secretsSet(p);
    if (!mounted) return;
    setState(() {
      _values
        ..clear()
        ..addAll(values);
      _secretsSet = secrets;
      for (final f in p.settings.where((f) => const ['text', 'url', 'password', 'number'].contains(f.type))) {
        _text[f.id] ??= TextEditingController(text: f.secret ? '' : '${values[f.id] ?? ''}');
      }
      _loaded = true;
    });
  }

  Map<String, Object?> _collect() {
    final out = Map<String, Object?>.of(_values);
    for (final f in p.settings) {
      final c = _text[f.id];
      if (c == null) continue;
      if (f.secret) {
        // Blank keeps the stored secret.
        out[f.id] = c.text.isEmpty ? null : c.text;
      } else if (f.type == 'number') {
        out[f.id] = num.tryParse(c.text.trim());
      } else {
        out[f.id] = c.text.trim();
      }
    }
    return out;
  }

  String? _missing() {
    for (final f in p.settings.where((f) => f.required)) {
      final v = f.secret ? (_text[f.id]?.text.isNotEmpty == true || _secretsSet.contains(f.id)) : '${_collect()[f.id] ?? ''}'.isNotEmpty;
      if (!v) return 'Fill in ${f.label}';
    }
    return null;
  }

  Future<void> _save({bool quiet = false}) async {
    await Packages.instance.save(p, _collect());
    for (final f in p.settings.where((f) => f.secret)) {
      _text[f.id]?.clear();
    }
    final secrets = await Packages.instance.secretsSet(p);
    if (!mounted) return;
    setState(() {
      _secretsSet = secrets;
      _dirty = false;
      if (!quiet) _say('Saved', bad: false);
    });
  }

  void _say(String s, {required bool bad}) {
    _status = s;
    _statusBad = bad;
  }

  Future<void> _run(String id, Future<String> Function() job) async {
    final missing = _missing();
    if (missing != null) {
      setState(() => _say(missing, bad: true));
      return;
    }
    setState(() {
      _busy = id;
      _status = null;
    });
    try {
      if (_dirty) await _save(quiet: true);
      final msg = await job();
      if (mounted) setState(() => _say(msg, bad: false));
    } on PackageError catch (e) {
      if (mounted) setState(() => _say(e.loginNeeded ? '${e.message}. Check your login.' : e.message, bad: true));
    } catch (e) {
      if (mounted) setState(() => _say('$e', bad: true));
    } finally {
      if (mounted) setState(() => _busy = null);
    }
  }

  Future<String> _action(PackageAction a) async {
    if (a.id == 'sync' && p.can(capLibrarySource)) {
      final s = await Packages.instance.sync(p);
      return 'Synced: ${s.tracks} tracks in your library (${s.added} new, ${s.removed} removed)';
    }
    final out = await Packages.instance.call(p, a.id);
    if (out is Map && out['message'] is String) return out['message'] as String;
    if (out is Map && out['ok'] == true) return '${a.label}: done';
    return '${a.label}: $out';
  }

  @override
  Widget build(BuildContext context) {
    final account = _values['account']?.toString();
    return Scaffold(
      extendBodyBehindAppBar: true,
      appBar: AppBar(
        actions: [
          if (_dirty) TextButton(onPressed: () => _save(), child: const Text('Save')),
        ],
      ),
      body: GeckoBackdrop(
        child: SafeArea(
          child: !_loaded
              ? const Center(child: CircularProgressIndicator())
              : ListView(
                  padding: const EdgeInsets.fromLTRB(16, 4, 16, 28),
                  children: [
                    Padding(
                      padding: const EdgeInsets.fromLTRB(4, 0, 4, 14),
                      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                        const Text('PACKAGE SETTINGS', style: TextStyle(fontFamily: 'monospace', fontSize: 11, letterSpacing: 2.4, fontWeight: FontWeight.w700, color: GeckoColors.iris)),
                        const SizedBox(height: 6),
                        Text(p.name, style: Theme.of(context).textTheme.displaySmall),
                        if (p.description.isNotEmpty) ...[
                          const SizedBox(height: 4),
                          Text(p.description, style: const TextStyle(color: GeckoColors.inkSoft)),
                        ],
                      ]),
                    ),
                    if (p.login == 'browser')
                      _panel([
                        ListTile(
                          leading: const Icon(Icons.account_circle_outlined),
                          title: Text(account != null ? 'Logged in as $account' : 'Not logged in'),
                          trailing: _busy == 'login'
                              ? const SizedBox.square(dimension: 22, child: CircularProgressIndicator(strokeWidth: 2))
                              : account != null
                                  ? TextButton(
                                      onPressed: () => _run('login', () async {
                                        await Packages.instance.logout(p);
                                        await _load();
                                        return 'Logged out';
                                      }),
                                      child: const Text('Log out'),
                                    )
                                  : FilledButton(
                                      onPressed: () => _run('login', () async {
                                        final who = await Packages.instance.login(p);
                                        await _load();
                                        return who != null ? 'Logged in as $who' : 'Logged in';
                                      }),
                                      child: const Text('Log in'),
                                    ),
                        ),
                      ]),
                    if (p.settings.isNotEmpty) _panel([for (final f in p.settings) _field(f)]),
                    if (p.actions.isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.only(top: 4, bottom: 8),
                        child: Wrap(spacing: 10, runSpacing: 10, children: [
                          for (final a in p.actions)
                            FilledButton.tonal(
                              onPressed: _busy != null ? null : () => _run(a.id, () => _action(a)),
                              child: _busy == a.id
                                  ? const SizedBox.square(dimension: 18, child: CircularProgressIndicator(strokeWidth: 2))
                                  : Text(a.label),
                            ),
                        ]),
                      ),
                    if (_status != null)
                      Padding(
                        padding: const EdgeInsets.all(8),
                        child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
                          Icon(_statusBad ? Icons.error_outline_rounded : Icons.check_circle_outline_rounded, color: _statusBad ? GeckoColors.danger : GeckoColors.good, size: 20),
                          const SizedBox(width: 10),
                          Expanded(child: Text(_status!, style: TextStyle(color: _statusBad ? GeckoColors.danger : GeckoColors.ink))),
                        ]),
                      ),
                    if (p.permissions.isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.fromLTRB(8, 16, 8, 0),
                        child: Text('Uses: ${p.permissions.map(_permission).join(', ')}', style: const TextStyle(color: GeckoColors.muted, fontSize: 12.5)),
                      ),
                  ],
                ),
        ),
      ),
    );
  }

  static String _permission(String p) => switch (p) {
        'network' => 'the internet',
        'storage.audio' => 'your music files',
        _ => p,
      };

  Widget _panel(List<Widget> children) => Padding(
        padding: const EdgeInsets.only(bottom: 12),
        child: GlassPanel(padding: const EdgeInsets.symmetric(vertical: 8, horizontal: 4), radius: 22, child: Column(children: children)),
      );

  void _changed(String id, Object? v) => setState(() {
        _values[id] = v;
        _dirty = true;
      });

  Widget _field(SettingField f) {
    final help = f.help == null ? null : Text(f.help!, style: const TextStyle(color: GeckoColors.inkSoft, fontSize: 12.5));
    switch (f.type) {
      case 'toggle':
        return SwitchListTile(
          title: Text(f.label),
          subtitle: help,
          value: _values[f.id] == true || _values[f.id] == 'true',
          onChanged: (v) => _changed(f.id, v),
        );
      case 'select':
        final current = '${_values[f.id] ?? f.defaultValue ?? (f.options.isEmpty ? '' : f.options.first.$1)}';
        return ListTile(
          title: Text(f.label),
          subtitle: help,
          trailing: DropdownButton<String>(
            value: f.options.any((o) => o.$1 == current) ? current : null,
            items: [for (final (v, l) in f.options) DropdownMenuItem(value: v, child: Text(l))],
            onChanged: (v) => _changed(f.id, v),
          ),
        );
      default:
        final secretSet = f.secret && _secretsSet.contains(f.id);
        return Padding(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
          child: TextField(
            controller: _text[f.id],
            obscureText: f.secret,
            keyboardType: switch (f.type) {
              'url' => TextInputType.url,
              'number' => const TextInputType.numberWithOptions(decimal: true),
              _ => TextInputType.text,
            },
            autocorrect: false,
            onChanged: (_) => setState(() => _dirty = true),
            decoration: InputDecoration(
              labelText: f.label + (f.required ? ' *' : ''),
              hintText: secretSet ? 'Saved (type to change)' : f.placeholder,
              helperText: f.help,
              helperMaxLines: 3,
              suffixIcon: secretSet
                  ? IconButton(
                      tooltip: 'Forget',
                      icon: const Icon(Icons.backspace_outlined),
                      onPressed: () async {
                        await Packages.instance.save(p, {f.id: ''});
                        final s = await Packages.instance.secretsSet(p);
                        if (mounted) setState(() => _secretsSet = s);
                      },
                    )
                  : null,
            ),
          ),
        );
    }
  }
}
