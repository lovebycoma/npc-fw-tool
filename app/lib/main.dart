import 'package:material_ui/material_ui.dart';

import 'home.dart';
import 'l10n/app_localizations.dart';

void main() => runApp(const LedApp());

/// Seed of the colour scheme: amber, the colour of an indicator LED (also the launcher icon's background).
const seed = Color(0xFF7C5800);

class LedApp extends StatelessWidget {
  const LedApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      onGenerateTitle: (context) => AppLocalizations.of(context).appTitle,
      theme: theme(Brightness.light),
      darkTheme: theme(Brightness.dark),
      localizationsDelegates: const [AppLocalizations.delegate, ...GlobalMaterialLocalizations.delegates],
      supportedLocales: AppLocalizations.supportedLocales,
      home: const HomePage(),
    );
  }
}

/// Standard Material 3 components, themed after the design (large shapes, filled fields, switch with a check).
/// Material 3 Expressive is used where Flutter offers it officially, which so far is IconButton only.
ThemeData theme(Brightness brightness) {
  final scheme = ColorScheme.fromSeed(seedColor: seed, brightness: brightness);
  return ThemeData(
    colorScheme: scheme,
    cardTheme: CardThemeData(
      color: scheme.surfaceContainer,
      elevation: 0,
      margin: EdgeInsets.zero,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(28)),
    ),
    inputDecorationTheme: const InputDecorationTheme(filled: true),
    // Opts into the 2024 slider (gapped track, handle thumb); deprecated only because it will become the default.
    // ignore: deprecated_member_use
    sliderTheme: const SliderThemeData(year2023: false),
    switchTheme: SwitchThemeData(
      thumbIcon: WidgetStateProperty.resolveWith(
        (s) => s.contains(WidgetState.selected) ? const Icon(Icons.check) : null,
      ),
    ),
    iconButtonTheme: const IconButtonThemeData(variant: StyleVariant.material3Expressive),
  );
}
