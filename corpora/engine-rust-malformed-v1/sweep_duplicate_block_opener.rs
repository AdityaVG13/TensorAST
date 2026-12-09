pub async fn collect<F: std::future::Future<Output = usize>>(task: F) -> usize {{
    let first = async move { task.await + 1 };
    first.await
}
