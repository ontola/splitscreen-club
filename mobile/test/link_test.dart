import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/link.dart';

void main() {
  test('reads the lobby room QR', () {
    final link = parseHostLink('http://192.168.0.85:7913/?r=ABC234');
    expect(link.base.toString(), 'http://192.168.0.85:7913');
    expect(link.roomCode, 'ABC234');
  });

  test('reads a character QR', () {
    final link = parseHostLink(
        'http://192.168.0.85:7913/studio?claim=7d0c1d59-8c51-4d2e-8f4d-1f7b8b4b5a10&link_revision=3');
    expect(link.claim, '7d0c1d59-8c51-4d2e-8f4d-1f7b8b4b5a10');
    expect(link.linkRevision, 3);
    expect(link.roomCode, isNull);
  });

  test('a bare address gets the default web port', () {
    expect(parseHostLink('192.168.1.20').base.toString(),
        'http://192.168.1.20:7913');
    expect(parseHostLink('192.168.1.20:8000').base.port, 8000);
  });

  test('recognises hosted rooms and refuses other links', () {
    expect(
        parseHostLink('https://gamenight.ontola.io/?r=ABC234').hosted, isTrue);
    expect(() => parseHostLink('http://example.com/login'),
        throwsA(isA<LinkError>()));
    expect(() => parseHostLink('ftp://x'), throwsA(isA<LinkError>()));
  });

  test('room codes skip the ambiguous letters', () {
    expect(isRoomCode('ABC234'), isTrue);
    expect(isRoomCode('ABCIO1'), isFalse);
  });

  test('sign-in links work on the old and the new address', () {
    for (final origin in [
      'https://gamenight.ontola.io',
      'https://splitscreen.club',
      'https://gamepad.party'
    ]) {
      expect(
          SignInLink.parse(Uri.parse('$origin/auth/app#code=12345678'))?.code,
          '12345678');
    }
    expect(
        SignInLink.parse(
            Uri.parse('https://example.com/auth/app#code=12345678')),
        isNull);
  });

  test('the web build calls the API on the site name it was loaded from', () {
    // The API sends no CORS headers, so the website's other names must not
    // be sent across to gamenight.ontola.io.
    expect(apiOriginFor(Uri.parse('https://splitscreen.club/app/#/room')),
        'https://splitscreen.club');
    expect(apiOriginFor(Uri.parse('https://gamenight.ontola.io/app/')),
        'https://gamenight.ontola.io');
    // Phones, the GameNight PC's own web server and development builds keep
    // using the hosted API.
    expect(apiOriginFor(null), hostedOrigin);
    expect(apiOriginFor(Uri.parse('http://192.168.1.20:7913/mobile')),
        hostedOrigin);
    expect(apiOriginFor(Uri.parse('http://localhost:5000/')), hostedOrigin);
  });

  test('a room invite link opens the same room again', () {
    final link = roomInviteLink('mz7frq');
    expect(link.toString(), 'https://splitscreen.club/join?room=MZ7FRQ');
    final parsed = parseHostLink(link.toString());
    expect(parsed.hosted, isTrue);
    expect(parsed.roomCode, 'MZ7FRQ');
  });
}
