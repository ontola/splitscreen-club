import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/account.dart';
import 'package:gamenight/app_state.dart';
import 'package:gamenight/avatar.dart';
import 'package:gamenight/faces.dart';
import 'package:gamenight/link.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

const browser =
    'b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0';
const session =
    'c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1';

/// splitscreen.club as the app sees it: cookies for sign-in, then a
/// bearer session for everything else.
class FakeCloud {
  final calls = <String>[];
  final bodies = <String, dynamic>{};
  int revision = 3;
  String email = 'joep@example.com';
  Map<String, dynamic>? workspace;
  String status = 'none';
  bool conflictOnce = false;

  late final client = MockClient((request) async {
    final key = '${request.method} ${request.url.path}';
    calls.add(key);
    if (request.body.isNotEmpty) bodies[key] = jsonDecode(request.body);
    if (request.url.path.startsWith('/auth/email/') &&
        request.headers['Origin'] != 'https://splitscreen.club') {
      return http.Response('', 403);
    }
    switch (key) {
      case 'POST /auth/email/request':
        return http.Response('', 204, headers: {
          'set-cookie':
              'gn_email=$browser; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=600'
        });
      case 'POST /auth/email/verify':
        if (request.headers['Cookie'] != 'gn_email=$browser') {
          return http.Response('', 401);
        }
        // Six digits as mailed today, eight for older links.
        if (!['123456', '12345678'].contains(bodies[key]['code'])) {
          return http.Response('', 401);
        }
        return http.Response('', 204, headers: {
          'set-cookie':
              'gn_session=$session; Path=/; HttpOnly; Secure; SameSite=Lax; '
                  'Max-Age=86400,gn_email=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0'
        });
    }
    if (request.headers['Authorization'] != 'Bearer $session') {
      return http.Response('', 401);
    }
    switch (key) {
      case 'GET /v1/me':
        return http.Response(
            jsonEncode({
              'id': 'acc1',
              'email': email,
              'profile': {
                'display_name': 'Joep',
                'skin_color': '#c58c85',
                'avatar': ''
              }
            }),
            200);
      case 'GET /v1/me/studio':
        return http.Response(
            jsonEncode({
              'revision': revision,
              'profile': {
                'display_name': 'Joep',
                'skin_color': '#c58c85',
                'avatar': ''
              },
              'workspace': workspace,
            }),
            200);
      case 'PUT /v1/me/studio':
        final body = bodies[key] as Map<String, dynamic>;
        if (conflictOnce || body['revision'] != revision) {
          conflictOnce = false;
          revision++;
          return http.Response('', 409);
        }
        revision++;
        workspace = body['workspace'] as Map<String, dynamic>;
        return http.Response(jsonEncode({...body, 'revision': revision}), 200);
      case 'POST /v1/rooms/join':
        if (bodies[key]['code'] != 'ABC234') return http.Response('', 404);
        status = 'waiting';
        return http.Response('{}', 200);
      case 'GET /v1/rooms/status':
        return http.Response(
            jsonEncode({
              'status': status,
              if (status != 'none') 'room_code': 'ABC234',
              if (status == 'connected') ...{
                'players': 2,
                'fresh': true,
                'discovery': {'current': 'hexstead', 'next': null},
              },
            }),
            200);
      case 'POST /v1/pairing/unlink':
      case 'POST /v1/rooms/cancel':
        status = 'none';
        return http.Response('', 204);
      case 'DELETE /v1/session':
      case 'DELETE /v1/me':
        return http.Response('', 204);
      case 'POST /v1/me/email':
        return http.Response(jsonEncode({'request': 'r' * 64}), 200);
      case 'POST /v1/me/email/verify':
        if (bodies[key]['code'] != '87654321') return http.Response('', 403);
        email = 'new@example.com';
        return http.Response(jsonEncode({'email': email}), 200);
    }
    return http.Response('', 404);
  });
}

void main() {
  late FakeCloud cloud;
  late AppState state;

  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    cloud = FakeCloud();
    state = AppState(await SharedPreferences.getInstance(),
        cloud: CloudApi(client: cloud.client));
  });

  tearDown(() => state.dispose());

  test('signing in takes the saved player and keeps this phone’s faces',
      () async {
    state.setFace(randomFace());
    final mine = state.currentArtwork.data;
    final saved = Artwork(id: 'web1', name: 'From the web', data: randomFace());
    cloud.workspace = jsonDecode(encodeBackup(Backup(
        username: 'Joep',
        skinColor: '#c58c85',
        activeArtworkId: 'web1',
        artworks: [saved]))) as Map<String, dynamic>;

    await state.requestSignInCode(' Joep@Example.com ');
    expect(state.accountEmail, 'joep@example.com');
    expect(cloud.bodies['POST /auth/email/request']['client'], 'app');
    expect(cloud.bodies['POST /auth/email/request']['code_digits'], 6);
    await expectLater(
        state.verifySignInCode('00000000'), throwsA(isA<Exception>()));
    // A wrong code keeps the binding so the right one still works.
    await state.requestSignInCode('joep@example.com');
    final message = await state.verifySignInCode('12345678');

    expect(message, contains('saved player'));
    expect(state.signedIn, isTrue);
    expect(state.prefs.getString('cloud_token'), session);
    expect(state.name, 'Joep');
    expect(state.skinColor, '#c58c85');
    expect(state.artworks.map((a) => a.name), contains('From the web'));
    expect(
        state.artworks.any((a) => encodeAvatar(a.data) == encodeAvatar(mine)),
        isTrue);
    // Everything goes back up, so the account has this phone's faces too.
    final put = cloud.bodies['PUT /v1/me/studio'] as Map<String, dynamic>;
    expect(put['profile']['display_name'], 'Joep');
    expect((put['workspace']['artworks'] as List).length, 2);
  });

  test('signing in drops the random face nobody drew', () async {
    final saved = Artwork(id: 'web1', name: 'From the web', data: randomFace());
    cloud.workspace = jsonDecode(encodeBackup(Backup(
        username: 'Joep',
        skinColor: '#c58c85',
        activeArtworkId: 'web1',
        artworks: [saved]))) as Map<String, dynamic>;
    await state.requestSignInCode('joep@example.com');
    await state.verifySignInCode('12345678');
    expect(state.artworks.map((a) => a.name), ['From the web']);
    expect(state.currentArtworkId, state.artworks.single.id);
    final put = cloud.bodies['PUT /v1/me/studio'] as Map<String, dynamic>;
    expect((put['workspace']['artworks'] as List).length, 1);
  });

  test('a face deleted on another device stays deleted here', () async {
    final keep = Artwork(id: 'web1', name: 'Keep', data: randomFace());
    final gone = Artwork(id: 'web2', name: 'Gone', data: randomFace());
    Map<String, dynamic> workspace(List<Artwork> list) =>
        jsonDecode(encodeBackup(Backup(
            username: 'Joep',
            skinColor: '#c58c85',
            activeArtworkId: 'web1',
            artworks: list))) as Map<String, dynamic>;
    cloud.workspace = workspace([keep, gone]);
    await state.requestSignInCode('joep@example.com');
    await state.verifySignInCode('12345678');
    await Future<void>.delayed(const Duration(milliseconds: 500));
    expect(state.artworks.map((a) => a.name), ['Keep', 'Gone']);
    expect(state.prefs.getBool('account_dirty'), isNull);

    // Another device deletes one; this phone takes that on its next look.
    cloud.workspace = workspace([keep]);
    cloud.revision++;
    final puts = cloud.calls.where((c) => c == 'PUT /v1/me/studio').length;
    await state.refreshFaces();
    expect(state.artworks.map((a) => a.name), ['Keep']);
    await Future<void>.delayed(const Duration(milliseconds: 500));
    expect((cloud.workspace!['artworks'] as List).length, 1,
        reason: 'the deleted face is not merged back into the account');

    // Nothing changed elsewhere: nothing is saved again.
    final after = cloud.calls.where((c) => c == 'PUT /v1/me/studio').length;
    expect(after, greaterThanOrEqualTo(puts));
    await state.refreshFaces();
    await Future<void>.delayed(const Duration(milliseconds: 500));
    expect(cloud.calls.where((c) => c == 'PUT /v1/me/studio').length, after);
  });

  test('deleting a face you are not wearing reaches the account', () async {
    await state.requestSignInCode('joep@example.com');
    await state.verifySignInCode('12345678');
    state.newArtwork(name: 'Second');
    await Future<void>.delayed(const Duration(milliseconds: 500));
    expect((cloud.workspace!['artworks'] as List).length, 2);
    final other = state.artworks.firstWhere((a) => a.name != 'Second');
    state.deleteArtwork(other.id);
    await Future<void>.delayed(const Duration(milliseconds: 500));
    expect((cloud.workspace!['artworks'] as List).map((a) => a['name']),
        ['Second']);
  });

  test('a save that lost a race is retried on the newest revision', () async {
    await state.requestSignInCode('joep@example.com');
    await state.verifySignInCode('12345678');
    cloud.conflictOnce = true;
    state.setName('Panda');
    await state.pushProfile();
    await Future<void>.delayed(const Duration(milliseconds: 10));
    expect(
        (cloud.bodies['PUT /v1/me/studio'] as Map)['profile']['display_name'],
        'Panda');
    expect(cloud.calls.where((c) => c == 'PUT /v1/me/studio').length,
        greaterThanOrEqualTo(2));
  });

  test('a room code joins an online room after signing in', () async {
    await state.requestSignInCode('joep@example.com');
    await state.verifySignInCode('12345678');

    await expectLater(
        state.joinHostedRoom('ZZZ234'), throwsA(isA<Exception>()));
    final message = await state.joinHostedRoom('ABC234');
    expect(message, contains('door'));
    expect(state.inHostedRoom, isTrue);
    expect(state.hostedRoom!.waiting, isTrue);

    cloud.status = 'connected';
    await state.refreshHostedRoom();
    expect(state.hostedRoom!.connected, isTrue);
    expect(state.hostedRoom!.current, 'hexstead');

    await state.leaveHostedRoom();
    expect(state.inHostedRoom, isFalse);
    expect(cloud.calls, contains('POST /v1/pairing/unlink'));
  });

  test('hosted lobby QR codes are understood', () {
    final pair = parseHostLink('https://splitscreen.club/studio#pair=t1');
    expect(pair.hosted, isTrue);
    expect(pair.pair, 't1');
    expect(
        parseHostLink('https://splitscreen.club/join#room=abc234').roomCode,
        'ABC234');
  });

  test('the link in the email finishes the sign-in, even after a restart',
      () async {
    final link = SignInLink.parse(
        Uri.parse('https://splitscreen.club/auth/app#code=12345678'))!;
    expect(link.code, '12345678');
    expect(
        SignInLink.parse(
                Uri.parse('https://gamenight.ontola.io/auth/app#code=123456'))!
            .code,
        '123456');
    for (final other in [
      'https://splitscreen.club/auth/login#code=12345678',
      'https://splitscreen.club/auth/app',
      'https://splitscreen.club/auth/app#code=1234',
      'https://splitscreen.club/studio#code=12345678',
      'https://evil.example/auth/app#code=12345678',
      'http://splitscreen.club/auth/app#code=12345678',
    ]) {
      expect(SignInLink.parse(Uri.parse(other)), isNull, reason: other);
    }

    await expectLater(state.signInWithLink(link), throwsA(isA<Exception>()),
        reason: 'no code was asked for on this phone');

    await state.requestSignInCode('joep@example.com');
    state.dispose();
    state = AppState(state.prefs, cloud: CloudApi(client: cloud.client));
    expect(state.cloud.emailBinding, isNotNull,
        reason: 'the app was closed while checking email');
    final message = await state.signInWithLink(link);
    expect(message, startsWith('Signed in'));
    expect(state.signedIn, isTrue);
    expect(state.prefs.getString('email_binding'), isNull);
    expect(await state.signInWithLink(link), 'You are already signed in.');
  });

  test('an expired session signs the phone out', () async {
    await state.requestSignInCode('joep@example.com');
    await state.verifySignInCode('12345678');
    state.cloud.token = 'd' * 64;
    await state.prefs.setString('cloud_token', 'd' * 64);
    final face = encodeAvatar(state.face);
    await state.loadAccount();
    expect(state.signedIn, isFalse);
    expect(state.prefs.getString('cloud_token'), isNull);
    expect(encodeAvatar(state.face), isNot(face),
        reason: 'a signed-out phone must not look signed in');
  });

  test('signing out swaps the player for a new random one', () async {
    await state.requestSignInCode('joep@example.com');
    await state.verifySignInCode('12345678');
    state.setName('Joep');
    final face = encodeAvatar(state.face);
    await state.signOut();
    expect(state.signedIn, isFalse);
    expect(state.name, isNot('Joep'));
    expect(state.prefs.getString('player_name'), state.name);
    expect(encodeAvatar(state.face), isNot(face));
    expect(state.artworks, hasLength(1));
    expect(state.prefs.getString('starter_artwork'), state.currentArtworkId,
        reason: 'signing in again drops the random face for the account\'s');
  });

  test('changing email needs the mailed code; a wrong one keeps the session',
      () async {
    await state.requestSignInCode('joep@example.com');
    await state.verifySignInCode('12345678');
    expect(state.account?.email, 'joep@example.com');
    final request = await state.requestEmailChange('new@example.com');
    expect(cloud.bodies['POST /v1/me/email']['email'], 'new@example.com');
    await expectLater(state.confirmEmailChange(request, '11111111'),
        throwsA(isA<Exception>()));
    expect(state.signedIn, isTrue);
    await state.confirmEmailChange(request, '87654321');
    expect(state.account?.email, 'new@example.com');
    expect(state.prefs.getString('account_email'), 'new@example.com');
  });

  test('deleting the account signs out and forgets the email', () async {
    await state.requestSignInCode('joep@example.com');
    await state.verifySignInCode('12345678');
    await state.deleteAccount();
    expect(cloud.calls, contains('DELETE /v1/me'));
    expect(state.signedIn, isFalse);
    expect(state.accountEmail, isNull);
    expect(state.prefs.getString('cloud_token'), isNull);
  });
}
