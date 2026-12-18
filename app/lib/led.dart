import 'package:flutter/services.dart';

/// LED zones, named as the native side names them (`Led.Zone.id`).
enum Zone { front, ic, msr }

/// Colour channels of a zone, in r, g, b order.
const channelColors = ['red', 'green', 'blue'];

/// sysfs node of one channel: `red`, `red_ic`, `red_msr` …
String node(String color, Zone zone) => zone == Zone.front ? color : '${color}_${zone.name}';

/// A 0–255 RGB colour.
typedef Rgb = (int, int, int);

/// What the native side reports: root, LED channels and the stored settings.
class Status {
  const Status({
    required this.root,
    required this.value,
    required this.max,
    required this.addresses,
    required this.webhook,
    required this.port,
    required this.token,
    required this.restore,
    required this.error,
    required this.last,
  });

  factory Status.fromMap(Map<String, Object?> m) {
    final last = (m['last'] as List?)?.cast<int>() ?? const [0, 0, 0];
    return Status(
      root: m['root'] as bool? ?? false,
      value: (m['value'] as Map?)?.cast<String, int>() ?? const {},
      max: (m['max'] as Map?)?.cast<String, int>() ?? const {},
      addresses: (m['addresses'] as List?)?.cast<String>() ?? const [],
      webhook: m['webhook'] as bool? ?? false,
      port: m['port'] as int? ?? 8787,
      token: m['token'] as String? ?? '',
      restore: m['restore'] as bool? ?? false,
      error: m['error'] as String?,
      last: (last[0], last[1], last[2]),
    );
  }

  final bool root;

  /// Brightness per existing sysfs node.
  final Map<String, int> value;

  /// `max_brightness` per existing sysfs node.
  final Map<String, int> max;

  /// IPv4 addresses of this device, for the webhook URL.
  final List<String> addresses;
  final bool webhook;
  final int port;
  final String token;
  final bool restore;

  /// Why the service last switched the webhook off.
  final String? error;

  /// Last colour set from the app (restored after boot).
  final Rgb last;

  /// A zone's colour scaled to 0–255, or null when one of its channels is missing.
  Rgb? zone(Zone z) {
    final v = <int>[];
    for (final c in channelColors) {
      final n = node(c, z);
      final raw = value[n];
      if (raw == null) return null;
      final m = max[n] ?? 255;
      v.add(m <= 0 ? 0 : (raw * 255 / m).round().clamp(0, 255));
    }
    return (v[0], v[1], v[2]);
  }
}

/// Error codes from `set` and `test`.
enum LedError { noRoot, write }

/// Calls into the native side (MainActivity). Every call is queued on one background thread there.
class Led {
  static const _ch = MethodChannel('com.lovebycoma.npcled/led');

  static Future<Status> status() async =>
      Status.fromMap(await _ch.invokeMapMethod<String, Object?>('status') ?? const {});

  /// Writes a colour to the given zones.
  static Future<LedError?> set(List<Zone> zones, Rgb rgb) async {
    final (r, g, b) = rgb;
    return _error(
      await _ch.invokeMethod<String>('set', {
        'zones': [for (final z in zones) z.name],
        'r': r,
        'g': g,
        'b': b,
      }),
    );
  }

  /// Lights each colour of each zone in turn (about four seconds), then everything off.
  static Future<LedError?> test() async => _error(await _ch.invokeMethod<String>('test'));

  static Future<void> webhook({required bool on, required int port, required String token}) =>
      _ch.invokeMethod<void>('webhook', {'on': on, 'port': port, 'token': token});

  /// Stores a valid port or token; a running webhook restarts with them.
  static Future<void> save({int? port, String? token}) =>
      _ch.invokeMethod<void>('save', {'port': port, 'token': token});

  static Future<void> restore(bool on) => _ch.invokeMethod<void>('restore', {'on': on});

  static LedError? _error(String? code) => switch (code) {
    null => null,
    'no_root' => LedError.noRoot,
    _ => LedError.write,
  };
}
