import SwiftUI

struct ContentView: View {
    @State private var count = 0
    @State private var name: String = ""
    @Environment(\.colorScheme) var colorScheme
    @ObservedObject var model: ViewModel

    var body: some View {
        NavigationView {
            VStack(alignment: .leading, spacing: 12) {
                Text("Count: \(count)")
                    .font(.title)
                    .foregroundColor(colorScheme == .dark ? .white : .black)
                TextField("Name", text: $name)
                    .textFieldStyle(.roundedBorder)
                    .padding(.horizontal)
                HStack {
                    Button("Increment") {
                        count += 1
                    }
                    Button(action: reset) {
                        Label("Reset", systemImage: "arrow.counterclockwise")
                    }
                    .disabled(count == 0)
                }
                List(model.items, id: \.self) { item in
                    Text(item)
                }
                if count > 5 {
                    Text("That's a lot!")
                        .bold()
                }
            }
            .navigationTitle("Demo")
            .onAppear {
                model.refresh()
            }
        }
    }

    private func reset() {
        withAnimation(.easeInOut) {
            count = 0
        }
    }
}

struct ContentView_Previews: PreviewProvider {
    static var previews: some View {
        ContentView(model: ViewModel())
            .previewLayout(.sizeThatFits)
    }
}
