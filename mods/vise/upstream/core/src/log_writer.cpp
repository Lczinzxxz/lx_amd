#include <vise/log_writer.hpp>

#include <utility>

namespace vise::core {

LogWriter::~LogWriter()
{
    close();
}

bool LogWriter::open(const std::filesystem::path& path)
{
    close();
    try {
        stream_.open(path, std::ios::out | std::ios::trunc | std::ios::binary);
        if (!stream_.is_open())
            return false;
        {
            std::lock_guard<std::mutex> lock(mutex_);
            pending_.clear();
            queued_ = 0;
            written_ = 0;
            open_ = true;
            running_ = true;
        }
        thread_ = std::thread(&LogWriter::run, this);
        return true;
    } catch (...) {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            open_ = false;
            running_ = false;
        }
        try {
            stream_.close();
        } catch (...) {
        }
        return false;
    }
}

bool LogWriter::open_with_fallbacks(const std::vector<std::filesystem::path>& candidates,
                                    std::filesystem::path* opened_path)
{
    if (opened_path)
        opened_path->clear();
    for (std::size_t i = 0; i < candidates.size(); ++i) {
        const auto& candidate = candidates[i];
        if (candidate.empty())
            continue;
        if (i > 0u) {
            std::error_code ec;
            const auto parent = candidate.parent_path();
            if (!parent.empty())
                std::filesystem::create_directories(parent, ec);
        }
        if (open(candidate)) {
            if (opened_path)
                *opened_path = candidate;
            return true;
        }
    }
    return false;
}

void LogWriter::close() noexcept
{
    std::thread writer;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        // The writer drains what is queued before it stops (see run()).
        open_ = false;
        writer = std::move(thread_);
    }
    wake_.notify_all();
    if (writer.joinable()) {
        if (writer.get_id() == std::this_thread::get_id()) {
            writer.detach();
        } else {
            writer.join();
        }
    }
    {
        std::lock_guard<std::mutex> lock(mutex_);
        running_ = false;
        pending_.clear();
    }
    landed_.notify_all();
    try {
        if (stream_.is_open()) {
            stream_.flush();
            stream_.close();
        }
    } catch (...) {
    }
}

bool LogWriter::is_open() const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    return open_;
}

bool LogWriter::wait_written(std::unique_lock<std::mutex>& lock, uint64_t seq) noexcept
{
    try {
        return landed_.wait_for(lock, max_wait, [&] { return written_ >= seq || !running_; }) &&
               written_ >= seq;
    } catch (...) {
        return false;
    }
}

void LogWriter::write_line(std::string_view label, std::string_view message, bool urgent) noexcept
{
    try {
        std::unique_lock<std::mutex> lock(mutex_);
        if (!open_)
            return;
        if (pending_.size() >= max_pending_bytes) {
            // Wait for the batch in flight (or max_wait), then append regardless.
            (void)wait_written(lock, queued_);
            if (!open_)
                return;
        }
        pending_.push_back('[');
        pending_.append(label.data(), label.size());
        pending_.append("] ", 2);
        pending_.append(message.data(), message.size());
        pending_.push_back('\n');
        const uint64_t seq = ++queued_;
        wake_.notify_one();
        if (urgent)
            (void)wait_written(lock, seq);
    } catch (...) {
    }
}

bool LogWriter::flush() noexcept
{
    try {
        std::unique_lock<std::mutex> lock(mutex_);
        return wait_written(lock, queued_);
    } catch (...) {
        return false;
    }
}

uint64_t LogWriter::lines_queued() const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    return queued_;
}

uint64_t LogWriter::lines_written() const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    return written_;
}

void LogWriter::run() noexcept
{
    std::string batch;
    std::unique_lock<std::mutex> lock(mutex_);
    for (;;) {
        try {
            wake_.wait(lock, [&] { return !open_ || !pending_.empty(); });
        } catch (...) {
            break;
        }
        if (pending_.empty()) {
            if (!open_)
                break;
            continue;
        }
        // pending_ takes batch's emptied buffer, so steady logging reuses two buffers.
        batch.swap(pending_);
        const uint64_t upto = queued_;
        lock.unlock();
        try {
            stream_.write(batch.data(), static_cast<std::streamsize>(batch.size()));
            stream_.flush();
        } catch (...) {
        }
        batch.clear();
        lock.lock();
        written_ = upto;
        landed_.notify_all();
    }
    running_ = false;
    lock.unlock();
    landed_.notify_all();
}

} // namespace vise::core
