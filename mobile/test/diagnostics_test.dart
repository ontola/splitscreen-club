import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/diagnostics.dart';

void main() {
  test('routes in reports carry no ids or queries', () {
    expect(Diagnostics.route('/v1/rooms/status'), '/v1/rooms/status');
    expect(
        Diagnostics.route('/v1/rooms/ABC234/seat?x=1'), '/v1/rooms/:id/seat');
    expect(
        Diagnostics.route('/v1/reports/3f1c2a9e-1b2c-4d5e-8f90-123456789abc'),
        '/v1/reports/:id');
    expect(Diagnostics.route('/v1/catalog/space-racer'),
        '/v1/catalog/space-racer');
    expect(
        Diagnostics.route('/v1/rooms/mods?game=spellstorm'), '/v1/rooms/mods');
    expect(Diagnostics.route('/v1/games/42'), '/v1/games/:id');
  });
}
