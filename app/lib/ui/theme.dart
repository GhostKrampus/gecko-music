// Gecko's own look for the app's built-in screens (setup, store, sheets,
// tools): deep ink, iris and rose, glass panels and the Unbounded display
// font. Screens from packages draw themselves; this keeps everything around
// them in the same family.

import 'dart:ui' show ImageFilter;

import 'package:material_ui/material_ui.dart';

import '../player/effect.dart';

abstract final class GeckoColors {
  static const background = Color(0xFF06060A);
  static const sheet = Color(0xFF110F18);
  static const panel = Color(0x0FFFFFFF);
  static const raised = Color(0x17FFFFFF);
  static const line = Color(0x1CFFFFFF);
  static const ink = Color(0xFFF5F4FA);
  static const inkSoft = Color(0xFFB4B2C4);
  static const muted = Color(0xFF74728A);
  static const iris = Color(0xFF9D8CFF);
  static const rose = Color(0xFFFF6FAE);
  static const ice = Color(0xFF5BE7FF);
  static const good = Color(0xFF5BF0A5);
  static const warn = Color(0xFFFFB454);
  static const danger = Color(0xFFFF8A80);
  static const onAccent = Color(0xFF07060C);

  static const gradient = LinearGradient(colors: [iris, rose], begin: Alignment.topLeft, end: Alignment.bottomRight);
}

const geckoDisplayFont = 'GeckoDisplay';

ThemeData geckoTheme() {
  final scheme = ColorScheme.fromSeed(
    seedColor: GeckoColors.iris,
    brightness: Brightness.dark,
    surface: GeckoColors.background,
  ).copyWith(primary: GeckoColors.iris, secondary: GeckoColors.rose, onPrimary: GeckoColors.onAccent);
  final base = ThemeData(colorScheme: scheme, brightness: Brightness.dark, useMaterial3: true);
  final text = base.textTheme.apply(bodyColor: GeckoColors.ink, displayColor: GeckoColors.ink);
  TextStyle? display(TextStyle? s) => s?.copyWith(fontFamily: geckoDisplayFont, fontWeight: FontWeight.w600, letterSpacing: -0.5);
  return base.copyWith(
    scaffoldBackgroundColor: GeckoColors.background,
    textTheme: text.copyWith(
      displayLarge: display(text.displayLarge),
      displayMedium: display(text.displayMedium),
      displaySmall: display(text.displaySmall),
      headlineLarge: display(text.headlineLarge),
      headlineMedium: display(text.headlineMedium),
      headlineSmall: display(text.headlineSmall),
      titleLarge: display(text.titleLarge)?.copyWith(fontSize: 20),
    ),
    appBarTheme: const AppBarTheme(
      backgroundColor: Colors.transparent,
      surfaceTintColor: Colors.transparent,
      foregroundColor: GeckoColors.ink,
      centerTitle: false,
      titleTextStyle: TextStyle(fontFamily: geckoDisplayFont, fontSize: 22, fontWeight: FontWeight.w600, color: GeckoColors.ink, letterSpacing: -0.4),
    ),
    cardTheme: CardThemeData(
      color: GeckoColors.panel,
      surfaceTintColor: Colors.transparent,
      elevation: 0,
      margin: const EdgeInsets.symmetric(vertical: 6),
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(24),
        side: const BorderSide(color: GeckoColors.line),
      ),
    ),
    bottomSheetTheme: const BottomSheetThemeData(
      backgroundColor: GeckoColors.sheet,
      surfaceTintColor: Colors.transparent,
      dragHandleColor: GeckoColors.muted,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.vertical(top: Radius.circular(32))),
    ),
    dialogTheme: DialogThemeData(
      backgroundColor: GeckoColors.sheet,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(28)),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(
        backgroundColor: GeckoColors.iris,
        foregroundColor: GeckoColors.onAccent,
        minimumSize: const Size(0, 50),
        padding: const EdgeInsets.symmetric(horizontal: 22),
        textStyle: const TextStyle(fontWeight: FontWeight.w700, fontSize: 15),
        shape: const StadiumBorder(),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        foregroundColor: GeckoColors.ink,
        minimumSize: const Size(0, 46),
        side: const BorderSide(color: GeckoColors.line),
        shape: const StadiumBorder(),
      ),
    ),
    chipTheme: base.chipTheme.copyWith(
      backgroundColor: GeckoColors.raised,
      selectedColor: GeckoColors.iris.withValues(alpha: 0.3),
      side: const BorderSide(color: GeckoColors.line),
      shape: const StadiumBorder(),
      labelStyle: const TextStyle(color: GeckoColors.ink, fontWeight: FontWeight.w600),
    ),
    listTileTheme: const ListTileThemeData(iconColor: GeckoColors.inkSoft, textColor: GeckoColors.ink),
    dividerTheme: const DividerThemeData(color: GeckoColors.line, space: 1),
    snackBarTheme: SnackBarThemeData(
      backgroundColor: GeckoColors.sheet,
      contentTextStyle: const TextStyle(color: GeckoColors.ink),
      behavior: SnackBarBehavior.floating,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(16)),
    ),
    progressIndicatorTheme: const ProgressIndicatorThemeData(color: GeckoColors.iris),
    switchTheme: SwitchThemeData(
      thumbColor: WidgetStateProperty.resolveWith((s) => s.contains(WidgetState.selected) ? GeckoColors.onAccent : GeckoColors.inkSoft),
      trackColor: WidgetStateProperty.resolveWith((s) => s.contains(WidgetState.selected) ? GeckoColors.iris : GeckoColors.raised),
    ),
    pageTransitionsTheme: const PageTransitionsTheme(builders: {TargetPlatform.android: PredictiveBackPageTransitionsBuilder()}),
  );
}

/// The living iris and rose backdrop behind the app's own screens.
class GeckoBackdrop extends StatelessWidget {
  final Widget child;
  const GeckoBackdrop({super.key, required this.child});

  @override
  Widget build(BuildContext context) => Stack(
    fit: StackFit.expand,
    children: [
      const MeshEffect(
        base: GeckoColors.background,
        colors: [Color(0x8C9D8CFF), Color(0x6BFF6FAE), Color(0x295BE7FF), Color(0x4D9D8CFF)],
        intensity: 0.8,
        speed: 0.7,
      ),
      const DecoratedBox(
        decoration: BoxDecoration(
          gradient: LinearGradient(
            begin: Alignment.topCenter,
            end: Alignment.bottomCenter,
            colors: [Color(0x2606060A), Color(0x8C06060A), Color(0xE606060A)],
            stops: [0, 0.45, 1],
          ),
        ),
      ),
      child,
    ],
  );
}

/// A frosted panel.
class GlassPanel extends StatelessWidget {
  final Widget child;
  final EdgeInsetsGeometry padding;
  final double radius;
  const GlassPanel({super.key, required this.child, this.padding = const EdgeInsets.all(18), this.radius = 26});

  @override
  Widget build(BuildContext context) => ClipRRect(
    borderRadius: BorderRadius.circular(radius),
    child: BackdropFilter(
      filter: ImageFilter.blur(sigmaX: 14, sigmaY: 14),
      child: Container(
        padding: padding,
        decoration: BoxDecoration(
          color: GeckoColors.panel,
          borderRadius: BorderRadius.circular(radius),
          border: Border.all(color: GeckoColors.line),
        ),
        child: Material(type: MaterialType.transparency, child: child),
      ),
    ),
  );
}

/// The signature pill button: iris to rose.
class GradientButton extends StatelessWidget {
  final String label;
  final IconData? icon;
  final VoidCallback? onPressed;
  const GradientButton({super.key, required this.label, this.icon, this.onPressed});

  @override
  Widget build(BuildContext context) {
    final on = onPressed != null;
    return Opacity(
      opacity: on ? 1 : 0.45,
      child: DecoratedBox(
        decoration: BoxDecoration(
          gradient: GeckoColors.gradient,
          borderRadius: BorderRadius.circular(999),
          boxShadow: on ? [BoxShadow(color: GeckoColors.iris.withValues(alpha: 0.45), blurRadius: 28, offset: const Offset(0, 10))] : null,
        ),
        child: Material(
          type: MaterialType.transparency,
          child: InkWell(
            customBorder: const StadiumBorder(),
            onTap: onPressed,
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 22, vertical: 15),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (icon != null) ...[Icon(icon, size: 20, color: GeckoColors.onAccent), const SizedBox(width: 8)],
                  Flexible(
                    child: Text(
                      label,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(color: GeckoColors.onAccent, fontWeight: FontWeight.w700, fontSize: 15),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
