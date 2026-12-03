import Foundation

@main struct ModelsCheck {
    static func main() throws {
        let data = FileHandle.standardInput.readDataToEndOfFile()
        let snapshot = try Backend.decodeSnapshot(data)
        precondition(Set(snapshot.nodes.map(\.id)).count == snapshot.nodes.count)
        precondition(["on", "off", "starting", "unknown"].contains(snapshot.tun.state))
        precondition(Backend.shellQuote("a'b") == "'a'\\''b'")
        precondition(Backend.appleQuote("a\"b\\c\nd") == "\"a\\\"b\\\\c\\nd\"")
        var invalid = try JSONSerialization.jsonObject(with: data) as! [String: Any]
        for subscription in invalid["subscriptions"] as? [[String: Any]] ?? [] {
            precondition(subscription["url"] == nil, "Ordinary snapshots must not expose subscription links")
        }
        invalid["protocol"] = 1
        do {
            _ = try Backend.decodeSnapshot(JSONSerialization.data(withJSONObject: invalid))
            preconditionFailure("Accepted an incompatible helper protocol")
        } catch { }
        let failed = try JSONDecoder().decode(Connection.self, from: Data("{\"state\":\"unknown\",\"installed\":true,\"connection_state\":\"failed\"}".utf8))
        precondition(failed.canDisconnect, "A failed or stale runtime must still be stoppable")
        let named = try JSONDecoder().decode(Subscription.self, from: JSONSerialization.data(withJSONObject: ["key": "Original\n", "name": "Original", "count": 0, "nodes": [], "interval": 60, "updated": 0]))
        precondition(named.commandName == "Original\n" && named.name == "Original", "Display cleanup must preserve command identity")
        let secretURL = "https://example.org/subscription?token=private%2Btoken&plan=one"
        let subscriptionDetails = SubscriptionDetails(name: "Renamed \"Office\"", url: secretURL, interval: UInt64.max, revision: String(repeating: "a", count: 64))
        let editRequest = try Backend.subscriptionEditRequest(key: "--Original", details: subscriptionDetails)
        precondition(editRequest.arguments == ["sub", "edit", "--", "--Original"], "Subscription edits must keep the URL out of process arguments and preserve names beginning with a hyphen")
        let editData = Data(editRequest.input.utf8)
        let editFields = try JSONSerialization.jsonObject(with: editData) as! [String: Any]
        precondition(Set(editFields.keys) == Set(["name", "url", "interval", "revision"]))
        let decodedDetails = try Backend.decodeSubscriptionDetails(editData)
        precondition(decodedDetails.name == subscriptionDetails.name && decodedDetails.url == secretURL)
        precondition(decodedDetails.interval == UInt64.max && decodedDetails.revision == subscriptionDetails.revision, "Editing must preserve exact intervals and the concurrency revision")
        let largeIntervalSubscription = try JSONDecoder().decode(Subscription.self, from: Data("{\"name\":\"Long interval\",\"count\":0,\"nodes\":[],\"interval\":18446744073709551615,\"updated\":0}".utf8))
        precondition(largeIntervalSubscription.interval == UInt64.max, "A saved edit must remain decodable in ordinary snapshots")
        do {
            _ = try Backend.decodeSubscriptionDetails(JSONSerialization.data(withJSONObject: ["url": secretURL]))
            preconditionFailure("Accepted incomplete subscription details")
        } catch {
            precondition(!error.localizedDescription.contains("private%2Btoken"), "Decode errors must not expose source credentials")
        }
        let assets = try JSONDecoder().decode([String: Asset].self, from: Data("""
        {"geoip":{"url":"https://example.org/ip.dat","sha256":"abc","updated":0,"interval":600,"redacted":true},"geosite":{"url":"https://example.org/site.dat","sha256":"def","updated":0,"interval":900,"redacted":true}}
        """.utf8))
        let unchanged = Backend.geodataArguments(geoip: assets["geoip"]!.url, geosite: assets["geosite"]!.url, interval: "600", original: assets)
        precondition(unchanged == ["geodata", "update"], "Unedited source credentials or intervals would be replaced")
        let changed = Backend.geodataArguments(geoip: "https://example.org/new.dat", geosite: assets["geosite"]!.url, interval: "1200", original: assets)
        precondition(changed == ["geodata", "update", "--geoip-url", "https://example.org/new.dat", "--interval", "1200"])
        try Backend.validateController(Data("{\"protocol\":2,\"version\":\"test\",\"ready\":true}".utf8))
        precondition(Backend.requiresControllerInstallation(action: "install", compatible: true), "Explicit repair must replace even a compatible controller")
        precondition(!Backend.requiresControllerInstallation(action: "up", compatible: true))
        precondition(Backend.requiresControllerInstallation(action: "down", compatible: false))
        do {
            try Backend.validateController(Data("{\"version\":\"legacy\",\"ready\":true}".utf8))
            preconditionFailure("Accepted a legacy controller")
        } catch { }
        print("Native snapshot, subscription edit contract, protocol, geodata preservation and argument quoting checks passed")
    }
}
