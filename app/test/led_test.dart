import 'package:flutter_test/flutter_test.dart';
import 'package:npc_led/led.dart';
import 'package:npc_led/widgets.dart';

void main() {
  test('zone colour is scaled to 0-255 by each channel maximum', () {
    final s = Status.fromMap({
      'root': true,
      'value': {'red_ic': 127, 'green_ic': 0, 'blue_ic': 255, 'red': 1},
      'max': {'red_ic': 127, 'green_ic': 255, 'blue_ic': 255, 'red': 1},
      'last': [0, 0, 0],
    });
    expect(s.zone(Zone.ic), (255, 0, 255));
    // front has only `red`: unknown, not black.
    expect(s.zone(Zone.front), isNull);
  });

  test('sysfs node names', () {
    expect(node('red', Zone.front), 'red');
    expect(node('blue', Zone.msr), 'blue_msr');
  });

  test('hex', () {
    expect(hex((0, 255, 10)), '#00FF0A');
  });
}
