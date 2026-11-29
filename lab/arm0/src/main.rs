fn main() {
    if std::env::var_os("LAB_PROBES").is_some() { std::hint::black_box([arm0::probes::probe_get as usize,arm0::probes::probe_kind as usize,arm0::probes::probe_data_tag as usize,arm0::probes::probe_parent as usize,arm0::probes::probe_set_parent as usize,arm0::probes::probe_payload as usize,arm0::probes::probe_rare as usize,arm0::probes::probe_list_len as usize,arm0::probes::probe_list_first as usize,arm0::probes::probe_flags as usize,arm0::probes::probe_ident_symbol as usize,arm0::probes::probe_union_len as usize,arm0::probes::probe_new_token as usize]); }
    common::main_with("arm0", arm0::kernels::run);
}
