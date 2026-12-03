import SwiftUI

struct SubscriptionEditorSheet: View {
    let subscriptionKey: String
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @ViewState<String> private var name = ""
    @ViewState<String> private var url = ""
    @ViewState<String> private var interval = ""
    @ViewState<String?> private var revision = nil
    @ViewState<Bool> private var showURL = false
    @ViewState<Bool> private var loading = true
    @ViewState<Bool> private var saving = false
    @ViewState<String?> private var formError = nil
    @ViewState<UUID> private var loadGeneration = UUID()

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            Text("Edit subscription").font(.title2.bold())
            if loading {
                HStack { ProgressView().controlSize(.small); Text("Loading subscription…") }
            } else if revision != nil {
                Form {
                    TextField("Name", text: $name)
                    HStack {
                        if showURL { TextField("Subscription URL", text: $url) }
                        else { SecureField("Subscription URL", text: $url) }
                        Toggle("Show", isOn: $showURL).toggleStyle(.checkbox)
                            .accessibilityLabel("Show subscription URL")
                    }
                    TextField("Update interval, seconds", text: $interval)
                    Text("At least 60 seconds. Changing the link downloads and checks its servers before saving.")
                        .font(.caption).foregroundStyle(.secondary)
                }.textFieldStyle(.roundedBorder).disabled(saving)
            }
            if let formError {
                Label(formError, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                if saving { ProgressView().controlSize(.small) }
                if !loading && revision == nil { Button("Retry") { loadGeneration = UUID() } }
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(saving)
                Button("Save") { save() }.keyboardShortcut(.defaultAction)
                    .disabled(!valid || loading || saving || model.busy != nil)
            }
        }
        .padding(24).frame(width: 580).interactiveDismissDisabled(saving)
        .task(id: loadGeneration) { await load() }
        .onDisappear {
            url = ""
            revision = nil
            showURL = false
        }
    }

    private var valid: Bool {
        revision != nil
            && !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !url.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (UInt64(interval) ?? 0) >= 60
    }

    private func load() async {
        loading = true
        formError = nil
        defer { loading = false }
        do {
            let subscription = try await Backend.subscriptionDetails(named: subscriptionKey)
            guard !Task.isCancelled else { return }
            name = subscription.name
            url = subscription.url
            interval = String(subscription.interval)
            revision = subscription.revision
        } catch {
            if !Task.isCancelled { formError = error.localizedDescription }
        }
    }

    private func save() {
        guard let revision, let seconds = UInt64(interval), valid else { return }
        let subscription = SubscriptionDetails(
            name: name.trimmingCharacters(in: .whitespacesAndNewlines),
            url: url.trimmingCharacters(in: .whitespacesAndNewlines),
            interval: seconds,
            revision: revision
        )
        saving = true
        formError = nil
        Task {
            defer { saving = false }
            do {
                try await model.editSubscription(subscriptionKey, details: subscription)
                url = ""
                showURL = false
                dismiss()
            } catch { formError = error.localizedDescription }
        }
    }
}
