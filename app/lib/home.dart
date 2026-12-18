import 'dart:math';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'l10n/app_localizations.dart';
import 'led.dart';
import 'widgets.dart';

/// The whole UI: zone and colour, channel readout, boot restore, webhook and Tasker settings.
class HomePage extends StatefulWidget {
  const HomePage({super.key});

  @override
  State<HomePage> createState() => _HomePageState();
}

class _HomePageState extends State<HomePage> with WidgetsBindingObserver {
  Status? _status;
  String? _loadError;

  /// `all` or a [Zone] name.
  String _target = 'all';
  Rgb _rgb = (0, 0, 0);
  bool _rgbLoaded = false;
  bool _testing = false;

  /// Slider moves are coalesced: one write in flight, and only the newest colour is written after it.
  bool _writing = false;
  bool _dirty = false;

  final _port = TextEditingController();
  final _token = TextEditingController();

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _refresh();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _port.dispose();
    _token.dispose();
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    switch (state) {
      case AppLifecycleState.resumed:
        _refresh();
      case AppLifecycleState.inactive || AppLifecycleState.paused:
        _saveFields();
      default:
    }
  }

  Future<void> _refresh() async {
    try {
      final s = await Led.status();
      if (!mounted) return;
      setState(() {
        _status = s;
        _loadError = null;
        if (!_rgbLoaded) {
          _rgb = s.last;
          _rgbLoaded = true;
        }
        if (_port.text.isEmpty) _port.text = '${s.port}';
        if (_token.text.isEmpty) _token.text = s.token;
      });
    } on PlatformException catch (e) {
      if (mounted) setState(() => _loadError = e.message ?? e.code);
    }
  }

  List<Zone> get _zones => _target == 'all' ? Zone.values : [Zone.values.byName(_target)];

  void _setColor(Rgb c) {
    setState(() => _rgb = c);
    _push();
  }

  Future<void> _push() async {
    if (_writing) {
      _dirty = true;
      return;
    }
    _writing = true;
    LedError? err;
    do {
      _dirty = false;
      err = await _guard(() => Led.set(_zones, _rgb));
    } while (_dirty && err == null);
    _writing = false;
    if (err != null) _snack(_errorText(err));
    await _refresh();
  }

  Future<void> _allOff() async {
    setState(() => _rgb = (0, 0, 0));
    final err = await _guard(() => Led.set(Zone.values, (0, 0, 0)));
    if (err != null) _snack(_errorText(err));
    await _refresh();
  }

  Future<void> _test() async {
    setState(() => _testing = true);
    final err = await _guard(Led.test);
    if (!mounted) return;
    setState(() => _testing = false);
    if (err != null) _snack(_errorText(err));
    await _refresh();
  }

  /// Runs a native call; a channel failure is shown here and returns no error code.
  Future<LedError?> _guard(Future<LedError?> Function() call) async {
    try {
      return await call();
    } on PlatformException catch (e) {
      if (mounted) _snack(AppLocalizations.of(context).errFailed(e.message ?? e.code));
      return null;
    }
  }

  int? get _validPort {
    final p = int.tryParse(_port.text.trim());
    return p != null && p >= 1024 && p <= 65535 ? p : null;
  }

  String? get _validToken {
    final t = _token.text.trim();
    return t.length >= 8 ? t : null;
  }

  Future<void> _setWebhook(bool on) async {
    final l = AppLocalizations.of(context);
    final port = _validPort;
    final token = _validToken;
    if (on && port == null) return _snack(l.errPort);
    if (on && token == null) return _snack(l.errToken);
    await Led.webhook(on: on, port: port ?? _status!.port, token: token ?? _status!.token);
    await _refresh();
    // The service binds the port after this returns; a failure shows up in the next status.
    await Future<void>.delayed(const Duration(seconds: 1));
    await _refresh();
  }

  Future<void> _saveFields() async {
    final port = _validPort;
    final token = _validToken;
    if (port == null && token == null) return;
    await Led.save(port: port, token: token);
  }

  Future<void> _newToken() async {
    final r = Random.secure();
    _token.text = List.generate(12, (_) => r.nextInt(256).toRadixString(16).padLeft(2, '0')).join();
    await _saveFields();
    await _refresh();
  }

  String _errorText(LedError e) {
    final l = AppLocalizations.of(context);
    return switch (e) {
      LedError.noRoot => l.errNoRoot,
      LedError.write => l.errWrite,
    };
  }

  void _snack(String text) {
    if (!mounted) return;
    ScaffoldMessenger.of(context)
      ..hideCurrentSnackBar()
      ..showSnackBar(SnackBar(content: Text(text)));
  }

  @override
  Widget build(BuildContext context) {
    final l = AppLocalizations.of(context);
    final s = _status;
    final t = Theme.of(context).textTheme;
    final scheme = Theme.of(context).colorScheme;
    return Scaffold(
      body: CustomScrollView(
        slivers: [
          SliverAppBar.large(
            title: Text(l.appTitle),
            actions: [
              if (s != null) RootChip(root: s.root),
              const SizedBox(width: 16),
            ],
          ),
          SliverPadding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 32),
            sliver: SliverList.list(
              children: [
                Text(l.appSubtitle, style: t.bodyMedium?.copyWith(color: scheme.onSurfaceVariant)),
                const SizedBox(height: 16),
                ..._body(l, s).expand((w) => [w, const SizedBox(height: 16)]),
              ],
            ),
          ),
        ],
      ),
    );
  }

  List<Widget> _body(AppLocalizations l, Status? s) {
    if (s == null) {
      return [
        if (_loadError != null) Notice(l.errFailed(_loadError!), error: true) else const LinearProgressIndicator(),
        DevicePreview(status: s),
      ];
    }
    if (!s.root) return [Notice(l.rootNoHelp, error: true), DevicePreview(status: s), _automation(l, s)];
    return [DevicePreview(status: s), _color(l), _channels(l, s), _boot(l, s), _automation(l, s)];
  }

  Widget _color(AppLocalizations l) {
    final t = Theme.of(context).textTheme;
    final swatches = <(Rgb, String)>[
      ((255, 0, 0), l.swatchRed),
      ((0, 255, 0), l.swatchGreen),
      ((0, 0, 255), l.swatchBlue),
      ((255, 255, 0), l.swatchYellow),
      ((0, 255, 255), l.swatchCyan),
      ((255, 0, 255), l.swatchMagenta),
      ((255, 255, 255), l.swatchWhite),
      ((0, 0, 0), l.swatchOff),
    ];
    final channels = [(l.swatchRed, 'red'), (l.swatchGreen, 'green'), (l.swatchBlue, 'blue')];
    final values = [_rgb.$1, _rgb.$2, _rgb.$3];
    return Section(
      title: l.colorTitle,
      hint: l.colorHint,
      children: [
        SegmentedButton<String>(
          showSelectedIcon: false,
          segments: [
            ButtonSegment(value: 'all', label: Text(l.zoneAll)),
            ButtonSegment(value: Zone.front.name, label: Text(l.zoneFront)),
            ButtonSegment(value: Zone.ic.name, label: Text(l.zoneIcShort)),
            ButtonSegment(value: Zone.msr.name, label: Text(l.zoneMsr)),
          ],
          selected: {_target},
          onSelectionChanged: (v) => setState(() => _target = v.first),
        ),
        const SizedBox(height: 20),
        for (final row in [swatches.sublist(0, 4), swatches.sublist(4)]) ...[
          Row(
            children: [
              for (final (c, name) in row)
                Expanded(
                  child: Swatch(color: c, label: name, selected: _rgb == c, onTap: () => _setColor(c)),
                ),
            ],
          ),
          const SizedBox(height: 12),
        ],
        const SizedBox(height: 4),
        for (var i = 0; i < 3; i++) ...[
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 4),
            child: Row(
              children: [
                Text(channels[i].$1, style: t.titleSmall),
                const Spacer(),
                Text('${values[i]}', style: t.titleSmall?.copyWith(fontFamily: mono)),
              ],
            ),
          ),
          Slider(
            value: values[i].toDouble(),
            max: 255,
            activeColor: ledColors[channels[i].$2],
            onChanged: (v) {
              final next = [...values]..[i] = v.round();
              _setColor((next[0], next[1], next[2]));
            },
          ),
        ],
        const SizedBox(height: 12),
        Row(
          children: [
            Expanded(
              child: FilledButton.tonal(
                style: FilledButton.styleFrom(minimumSize: const Size.fromHeight(56)),
                onPressed: _testing ? null : _allOff,
                child: Text(l.btnAllOff),
              ),
            ),
            const SizedBox(width: 8),
            Expanded(
              child: FilledButton(
                style: FilledButton.styleFrom(minimumSize: const Size.fromHeight(56)),
                onPressed: _testing ? null : _test,
                child: Text(_testing ? l.testRunning : l.btnTest, maxLines: 1),
              ),
            ),
          ],
        ),
      ],
    );
  }

  Widget _channels(AppLocalizations l, Status s) {
    final t = Theme.of(context).textTheme;
    final scheme = Theme.of(context).colorScheme;
    if (s.value.isEmpty) return Section(title: l.channelsTitle, hint: l.channelsHint, children: [Text(l.noChannels)]);
    final names = {Zone.front: l.zoneFront, Zone.ic: 'IC _ic', Zone.msr: 'MSR _msr'};
    Widget cell(String color, Zone z) {
      final v = s.value[node(color, z)];
      final on = v != null && v > 0;
      final c = ledColors[color]!;
      return Padding(
        padding: const EdgeInsets.all(3),
        child: Container(
          height: 36,
          decoration: BoxDecoration(
            color: on ? c.withValues(alpha: 0.16) : scheme.surfaceContainerHighest,
            borderRadius: BorderRadius.circular(12),
          ),
          child: Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              Icon(Icons.circle, size: 8, color: on ? c : scheme.outline),
              const SizedBox(width: 6),
              Text(v?.toString() ?? '–', style: t.labelLarge?.copyWith(fontFamily: mono)),
            ],
          ),
        ),
      );
    }

    return Section(
      title: l.channelsTitle,
      hint: l.channelsHint,
      children: [
        Table(
          columnWidths: const {0: IntrinsicColumnWidth()},
          defaultVerticalAlignment: TableCellVerticalAlignment.middle,
          children: [
            TableRow(
              children: [
                const SizedBox(),
                for (final c in channelColors)
                  Center(
                    child: Text(
                      c,
                      style: t.labelMedium?.copyWith(fontFamily: mono, color: scheme.onSurfaceVariant),
                    ),
                  ),
              ],
            ),
            for (final z in Zone.values)
              TableRow(
                children: [
                  Padding(
                    padding: const EdgeInsets.only(right: 8),
                    child: Text(names[z]!, style: t.labelLarge),
                  ),
                  for (final c in channelColors) cell(c, z),
                ],
              ),
          ],
        ),
      ],
    );
  }

  Widget _boot(AppLocalizations l, Status s) {
    return Section(
      title: l.bootTitle,
      children: [
        SwitchListTile(
          contentPadding: EdgeInsets.zero,
          title: Text(l.restoreOnBoot),
          subtitle: Text(l.restoreOnBootHint),
          value: s.restore,
          onChanged: (on) async {
            await Led.restore(on);
            await _refresh();
          },
        ),
      ],
    );
  }

  Widget _automation(AppLocalizations l, Status s) {
    final t = Theme.of(context).textTheme;
    final token = _token.text.trim();
    final url = 'http://${s.addresses.firstOrNull ?? '?'}:${s.port}/led?zone=ic&color=red&token=$token';
    return Section(
      title: l.autoTitle,
      hint: l.autoHint,
      children: [
        SwitchListTile(
          contentPadding: EdgeInsets.zero,
          title: Text(l.webhookEnable),
          subtitle: Text(l.webhookEnableHint),
          value: s.webhook,
          onChanged: _setWebhook,
        ),
        if (s.error != null) ...[const SizedBox(height: 8), Notice(s.error!)],
        const SizedBox(height: 12),
        Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Expanded(
              flex: 2,
              child: TextField(
                controller: _port,
                decoration: InputDecoration(labelText: l.port),
                keyboardType: TextInputType.number,
                inputFormatters: [FilteringTextInputFormatter.digitsOnly, LengthLimitingTextInputFormatter(5)],
                style: const TextStyle(fontFamily: mono),
                onSubmitted: (_) => _saveFields().then((_) => _refresh()),
              ),
            ),
            const SizedBox(width: 8),
            Expanded(
              flex: 5,
              child: TextField(
                controller: _token,
                decoration: InputDecoration(
                  labelText: l.token,
                  suffixIcon: IconButton(tooltip: l.tokenNew, icon: const Icon(Icons.refresh), onPressed: _newToken),
                ),
                style: const TextStyle(fontFamily: mono),
                autocorrect: false,
                enableSuggestions: false,
                onChanged: (_) => setState(() {}),
                onSubmitted: (_) => _saveFields().then((_) => _refresh()),
              ),
            ),
          ],
        ),
        if (s.webhook) ...[
          const SizedBox(height: 20),
          Text(l.webhookUrl, style: t.labelLarge),
          const SizedBox(height: 8),
          CodeBlock(url),
        ],
        const SizedBox(height: 20),
        Text(l.taskerTitle, style: t.labelLarge),
        const SizedBox(height: 8),
        CodeBlock(
          'Action  com.lovebycoma.npcled.SET\nExtras  token:$token\n        zone:ic  color:red\n        duration:500',
          copy: 'com.lovebycoma.npcled.SET',
        ),
        const SizedBox(height: 8),
        Text(l.taskerHelp, style: t.bodySmall),
      ],
    );
  }
}
