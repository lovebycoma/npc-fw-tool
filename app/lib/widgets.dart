import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'l10n/app_localizations.dart';
import 'led.dart';

/// Monospace text for values, nodes and code (Android's system monospace).
const mono = 'monospace';

/// Display colour of each sysfs channel colour.
const ledColors = {'red': Color(0xFFE53935), 'green': Color(0xFF1FA463), 'blue': Color(0xFF2F6FED)};

String hex(Rgb c) {
  final (r, g, b) = c;
  return '#${[r, g, b].map((v) => v.toRadixString(16).padLeft(2, '0')).join()}'.toUpperCase();
}

bool lit(Rgb c) => c != (0, 0, 0);

/// One card of the screen: title, optional hint, content.
class Section extends StatelessWidget {
  const Section({super.key, required this.title, this.hint, required this.children});

  final String title;
  final String? hint;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final t = Theme.of(context).textTheme;
    final scheme = Theme.of(context).colorScheme;
    return Card(
      child: Padding(
        padding: const EdgeInsets.fromLTRB(20, 20, 20, 24),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(title, style: t.headlineSmall?.copyWith(fontWeight: FontWeight.w700)),
            if (hint != null) ...[
              const SizedBox(height: 4),
              Text(hint!, style: t.bodyMedium?.copyWith(color: scheme.onSurfaceVariant)),
            ],
            const SizedBox(height: 16),
            ...children,
          ],
        ),
      ),
    );
  }
}

/// An inline message: error (red) or warning (secondary container).
class Notice extends StatelessWidget {
  const Notice(this.text, {super.key, this.error = false});

  final String text;
  final bool error;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final bg = error ? scheme.errorContainer : scheme.secondaryContainer;
    final fg = error ? scheme.onErrorContainer : scheme.onSecondaryContainer;
    return Container(
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(color: bg, borderRadius: BorderRadius.circular(16)),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(Icons.error_outline, color: fg),
          const SizedBox(width: 12),
          Expanded(
            child: Text(text, style: TextStyle(color: fg)),
          ),
        ],
      ),
    );
  }
}

/// Root state as a chip in the app bar.
class RootChip extends StatelessWidget {
  const RootChip({super.key, required this.root});

  final bool root;

  @override
  Widget build(BuildContext context) {
    final l = AppLocalizations.of(context);
    final scheme = Theme.of(context).colorScheme;
    final fg = root ? scheme.onTertiaryContainer : scheme.onErrorContainer;
    return Chip(
      avatar: Icon(Icons.circle, size: 10, color: fg),
      label: Text(root ? l.rootOk : l.rootNo, style: TextStyle(color: fg)),
      backgroundColor: root ? scheme.tertiaryContainer : scheme.errorContainer,
      side: BorderSide.none,
      shape: const StadiumBorder(),
    );
  }
}

/// The terminal drawn with its three indicators (front dot, IC slot, MSR strip) lit in their current colours,
/// and the colour of each zone below. Fixed dark colours: it pictures the hardware, not a themed surface.
class DevicePreview extends StatelessWidget {
  const DevicePreview({super.key, required this.status});

  /// Null while unknown (no root, or not read yet).
  final Status? status;

  @override
  Widget build(BuildContext context) {
    final l = AppLocalizations.of(context);
    final t = Theme.of(context).textTheme;
    Rgb? of(Zone z) => status?.root == true ? status!.zone(z) : null;
    final names = {Zone.front: l.zoneFront, Zone.ic: l.zoneIc, Zone.msr: l.zoneMsr};
    return Container(
      padding: const EdgeInsets.all(20),
      decoration: BoxDecoration(color: const Color(0xFF2E2A24), borderRadius: BorderRadius.circular(28)),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          AspectRatio(
            aspectRatio: 2.1,
            child: Container(
              decoration: BoxDecoration(
                color: const Color(0xFF1E1B17),
                borderRadius: BorderRadius.circular(16),
                border: Border.all(color: const Color(0xFF3D3830)),
              ),
              child: Column(
                children: [
                  Expanded(
                    child: Padding(
                      padding: const EdgeInsets.fromLTRB(14, 14, 18, 10),
                      child: Row(
                        children: [
                          Expanded(
                            flex: 3,
                            child: Container(
                              decoration: BoxDecoration(
                                color: const Color(0xFF121110),
                                borderRadius: BorderRadius.circular(8),
                              ),
                            ),
                          ),
                          const SizedBox(width: 18),
                          Expanded(
                            child: Column(
                              mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                              children: [
                                _Glow(color: of(Zone.front), width: 14, height: 14),
                                _Glow(color: of(Zone.ic), width: 46, height: 7),
                              ],
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                  Padding(
                    padding: const EdgeInsets.fromLTRB(24, 0, 24, 8),
                    child: _Glow(color: of(Zone.msr), width: double.infinity, height: 4),
                  ),
                ],
              ),
            ),
          ),
          const SizedBox(height: 16),
          Row(
            children: [
              for (final z in Zone.values)
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(names[z]!, style: t.labelMedium?.copyWith(color: Colors.white60)),
                      const SizedBox(height: 2),
                      Text(
                        switch (of(z)) {
                          null => l.stateUnknown,
                          final c when !lit(c) => l.stateOff,
                          final c => hex(c),
                        },
                        style: t.titleSmall?.copyWith(
                          color: Colors.white,
                          fontFamily: mono,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ],
                  ),
                ),
            ],
          ),
        ],
      ),
    );
  }
}

class _Glow extends StatelessWidget {
  const _Glow({required this.color, required this.width, required this.height});

  final Rgb? color;
  final double width;
  final double height;

  @override
  Widget build(BuildContext context) {
    final c = color;
    final on = c != null && lit(c);
    final fill = on ? Color.fromARGB(255, c.$1, c.$2, c.$3) : const Color(0xFF45403A);
    return AnimatedContainer(
      duration: const Duration(milliseconds: 200),
      width: width,
      height: height,
      decoration: BoxDecoration(
        color: fill,
        borderRadius: BorderRadius.circular(height),
        boxShadow: on ? [BoxShadow(color: fill.withValues(alpha: 0.7), blurRadius: 14, spreadRadius: 2)] : null,
      ),
    );
  }
}

/// A preset colour as a round button with its name.
class Swatch extends StatelessWidget {
  const Swatch({super.key, required this.color, required this.label, required this.selected, required this.onTap});

  final Rgb color;
  final String label;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final off = !lit(color);
    final fill = off ? scheme.surfaceContainerHighest : Color.fromARGB(255, color.$1, color.$2, color.$3);
    final onFill = ThemeData.estimateBrightnessForColor(fill) == Brightness.dark ? Colors.white : Colors.black;
    return Semantics(
      button: true,
      selected: selected,
      label: label,
      excludeSemantics: true,
      child: Column(
        children: [
          Material(
            color: fill,
            shape: CircleBorder(
              side: BorderSide(color: selected ? scheme.onSurface : scheme.outlineVariant, width: selected ? 3 : 1),
            ),
            clipBehavior: Clip.antiAlias,
            child: InkWell(
              onTap: onTap,
              child: SizedBox.square(
                dimension: 48,
                child: off
                    ? Icon(Icons.block, color: scheme.onSurfaceVariant)
                    : selected
                    ? Icon(Icons.check, color: onFill)
                    : null,
              ),
            ),
          ),
          const SizedBox(height: 6),
          Text(label, style: Theme.of(context).textTheme.labelMedium),
        ],
      ),
    );
  }
}

/// Monospace text in a tinted box, optionally with a copy button.
class CodeBlock extends StatelessWidget {
  const CodeBlock(this.text, {super.key, this.copy});

  final String text;

  /// Copied instead of [text] when given (e.g. a URL shown with line breaks).
  final String? copy;

  @override
  Widget build(BuildContext context) {
    final l = AppLocalizations.of(context);
    final scheme = Theme.of(context).colorScheme;
    return Container(
      padding: const EdgeInsets.fromLTRB(16, 12, 4, 12),
      decoration: BoxDecoration(color: scheme.surfaceContainerHighest, borderRadius: BorderRadius.circular(12)),
      child: Row(
        children: [
          Expanded(
            child: SelectableText(
              text,
              style: Theme.of(context).textTheme.bodySmall?.copyWith(fontFamily: mono, height: 1.5),
            ),
          ),
          IconButton(
            tooltip: l.copy,
            icon: const Icon(Icons.content_copy),
            onPressed: () async {
              await Clipboard.setData(ClipboardData(text: copy ?? text));
              if (context.mounted) {
                ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(l.copied)));
              }
            },
          ),
        ],
      ),
    );
  }
}
