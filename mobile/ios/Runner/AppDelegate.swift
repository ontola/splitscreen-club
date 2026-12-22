import Flutter
import UIKit
import UserNotifications

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate {
  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }

  /// With the scene lifecycle (Info.plist UIApplicationSceneManifest, which
  /// apps built with the iOS 27 SDK need to launch at all) the engine starts
  /// with the scene, so plugins and channels register here.
  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)
    FlutterMethodChannel(
      name: "gamenight/notifications",
      binaryMessenger: engineBridge.applicationRegistrar.messenger()
    ).setMethodCallHandler { call, result in
      if call.method == "clearRooms" {
        AppDelegate.clearRooms(nil)
        result(nil)
      } else {
        result(FlutterMethodNotImplemented)
      }
    }
  }

  /// The cloud's silent `room_gone` push (push.rs): the player is out of that
  /// room, so its "You're in room X" notification goes. iOS only wakes the app
  /// for it when the app was not swiped away; opening the app clears the rest.
  override func application(
    _ application: UIApplication,
    didReceiveRemoteNotification userInfo: [AnyHashable: Any],
    fetchCompletionHandler completionHandler: @escaping (UIBackgroundFetchResult) -> Void
  ) {
    if userInfo["kind"] as? String == "room_gone", let room = userInfo["closed_room"] as? String {
      AppDelegate.clearRooms(room)
    }
    super.application(
      application, didReceiveRemoteNotification: userInfo,
      fetchCompletionHandler: completionHandler)
  }

  /// Removes room notifications: the one for `room`, or all of them (bug
  /// reports, `kind` bug_report, stay).
  static func clearRooms(_ room: String?) {
    let center = UNUserNotificationCenter.current()
    center.getDeliveredNotifications { shown in
      let ids = shown.filter { note in
        let info = note.request.content.userInfo
        guard let code = info["room_code"] as? String, info["kind"] == nil else { return false }
        return room == nil || code == room
      }.map { $0.request.identifier }
      if !ids.isEmpty { center.removeDeliveredNotifications(withIdentifiers: ids) }
    }
  }
}
