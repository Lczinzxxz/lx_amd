// SPDX-License-Identifier: GPL-3.0-or-later
// The cover Windows' media controls hold for the track: nothing is downloaded.
#include "com.h"
#include "../artwork.h"
#include <shcore.h>
#include <windows.storage.streams.h>
#include <chrono>
#include <cstring>

namespace radio {
namespace {
using namespace ABI::Windows::Foundation;
using namespace ABI::Windows::Storage::Streams;
bool image(const std::vector<unsigned char>& b) {
    const bool png=b.size()>=24 && !std::memcmp(b.data(),"\x89PNG\r\n\x1a\n",8);
    const bool jpeg=b.size()>=3 && b[0]==0xff && b[1]==0xd8 && b[2]==0xff;
    const bool webp=b.size()>=12 && !std::memcmp(b.data(),"RIFF",4) && !std::memcmp(b.data()+8,"WEBP",4);
    // The host validates dimensions and decodes the bounded image.
    return png || jpeg || webp;
}
std::vector<unsigned char> cover(const std::string& track) {
    const auto manager=mediaManager();
    const auto session=spotifySession(manager.Get(),{});
    const auto properties=session ? mediaProperties(session.Get()) : nullptr;
    if (!properties || trackName(properties.Get())!=track) return {};
    ComPtr<IRandomAccessStreamReference> thumbnail;
    ComPtr<IAsyncOperation<IRandomAccessStreamWithContentType*>> asked;
    ComPtr<IRandomAccessStreamWithContentType> opened;
    ComPtr<IStream> stream;
    if (FAILED(properties->get_Thumbnail(&thumbnail)) || !thumbnail || FAILED(thumbnail->OpenReadAsync(&asked)) ||
        !finished(asked.Get(),1500) || FAILED(asked->GetResults(&opened)) || !opened ||
        FAILED(CreateStreamOverRandomAccessStream(opened.Get(),IID_PPV_ARGS(&stream)))) return {};
    std::vector<unsigned char> bytes;
    for (unsigned char part[16384];;) {
        ULONG n{};
        if (FAILED(stream->Read(part,sizeof part,&n)) || bytes.size()+n>Artwork::maxBytes) return {};
        if (!n) break;
        bytes.insert(bytes.end(),part,part+n);
    }
    return bytes;
}
}
Artwork::Artwork() { worker_=std::thread([this]{run();}); }
Artwork::~Artwork() { stop_.store(true); wake_.notify_all(); if(worker_.joinable())worker_.join(); }
void Artwork::request(const std::string& key,const std::string& url) {
    std::lock_guard lock(mutex_);
    if (key_==key && url_==url) return;
    key_=key; url_=url; bytes_.clear(); ++revision_; ++generation_;
    pending_=!url.empty(); wake_.notify_all();
}
uint64_t Artwork::revision() { std::lock_guard lock(mutex_); return revision_; }
size_t Artwork::copy(uint64_t revision,unsigned char *out,size_t capacity) {
    std::lock_guard lock(mutex_);
    if (revision!=revision_) return 0;
    if (out && capacity>=bytes_.size()) std::memcpy(out,bytes_.data(),bytes_.size());
    return bytes_.size();
}
void Artwork::run() noexcept {
    try {
        const Apartment apartment;
        while (!stop_.load()) {
            std::unique_lock lock(mutex_);
            wake_.wait(lock,[&]{return stop_.load() || pending_;});
            if (stop_.load()) return;
            const auto generation=generation_.load(); const auto track=url_; pending_=false;
            // Spotify hands the cover over shortly after the title.
            for (int attempt=0; attempt<12 && generation==generation_.load() && !stop_.load(); ++attempt) {
                lock.unlock();
                std::vector<unsigned char> bytes;
                try { bytes=cover(track); } catch (const std::exception&) { /* Tried again below. */ }
                lock.lock();
                if (generation==generation_.load() && image(bytes)) { bytes_=std::move(bytes); ++revision_; break; }
                wake_.wait_for(lock,std::chrono::milliseconds(300),[&]{return stop_.load() || generation!=generation_.load();});
            }
        }
    } catch (...) { /* Failed artwork leaves the station logo; audio continues. */ }
}
}
